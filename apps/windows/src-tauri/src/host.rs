// SPDX-License-Identifier: Apache-2.0
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const PREFERRED_PORT_START: u16 = 28_420;
const PREFERRED_PORT_SPAN: u16 = 1_000;
const PREFERRED_PORT_PROBES: u16 = 64;
const MAX_DIAGNOSTIC_LOG_BYTES: usize = 16 * 1024;
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_millis(2500);
static PORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct Host {
    pid: u32,
    stdin: Option<ChildStdin>,
    exited: Arc<AtomicBool>,
    exit_notify: Arc<(Mutex<bool>, Condvar)>,
    exit_rx: Option<mpsc::Receiver<()>>,
    wait_handle: Option<thread::JoinHandle<()>>,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

fn canonical_backend(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cpu" => Some("cpu"),
        "vulkan" => Some("vulkan"),
        "cuda" => Some("cuda"),
        _ => None,
    }
}

fn update_target_for_backend(arch: &str, backend: &str) -> String {
    match (arch, canonical_backend(backend)) {
        ("x86_64", Some(valid)) => format!("windows-x86_64-{valid}"),
        _ => format!("windows-{arch}-cpu"),
    }
}

fn wait_for_port_available_until(
    port: u16,
    timeout: Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if port == 0 {
        return Ok(());
    }
    let deadline = Instant::now() + timeout;
    loop {
        if is_cancelled() {
            return Err(crate::native::label("hostPortInUse").into());
        }
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                drop(listener);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if Instant::now() >= deadline {
                    return Err(crate::native::label("hostPortInUse").into());
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(_) => {
                return Err(crate::native::label("hostPortInUse").into());
            }
        }
    }
}

#[cfg(test)]
fn wait_for_port_available(port: u16, timeout: Duration) -> Result<(), String> {
    wait_for_port_available_until(port, timeout, &|| false)
}

pub fn read_port(path: &Path) -> Result<u16, String> {
    match fs::read_to_string(path) {
        Ok(value) => value
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| crate::native::label("hostPortInUse").into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(_) => Err(crate::native::label("hostPortInUse").into()),
    }
}

fn write_port_atomic(path: &Path, port: u16) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let seq = PORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("host-port");
    let tmp = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        write!(file, "{port}")?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn select_preferred_port() -> u16 {
    let seed = (std::process::id() as u16)
        .wrapping_add(PORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed) as u16);
    let start_offset = seed % PREFERRED_PORT_SPAN;
    for step in 0..PREFERRED_PORT_PROBES {
        let candidate = PREFERRED_PORT_START + ((start_offset + step) % PREFERRED_PORT_SPAN);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", candidate)) {
            drop(listener);
            return candidate;
        }
    }
    0
}

fn choose_bind_port_until(
    port_file: &Path,
    timeout: Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> (u16, u16) {
    let saved_port = read_port(port_file).unwrap_or(0);
    if saved_port != 0 && wait_for_port_available_until(saved_port, timeout, is_cancelled).is_ok() {
        return (saved_port, saved_port);
    }
    (saved_port, select_preferred_port())
}

#[cfg(test)]
fn choose_bind_port(port_file: &Path, timeout: Duration) -> (u16, u16) {
    choose_bind_port_until(port_file, timeout, &|| false)
}

fn handshake(data: &[u8], expected: u16) -> Option<Url> {
    let value: Value = serde_json::from_slice(data).ok()?;
    if value["type"] != "server.started"
        || value["protocol_version"] != 1
        || value["loopback"] != true
    {
        return None;
    }
    let url = Url::parse(value["origin"].as_str()?).ok()?;
    let port = url.port()?;
    if port == 0
        || (expected != 0 && expected != port)
        || url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url)
}

#[cfg(windows)]
fn own_tree(child: &mut Child) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    let result = unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            Err(std::io::Error::last_os_error())
        } else {
            let job = OwnedHandle::from_raw_handle(raw);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
                || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
            {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(job)
            }
        }
    };
    if result.is_err() {
        let _ = child.stdin.take();
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn signal_graceful_shutdown(pid: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
        GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) != 0
    }
    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

fn stop_child_gracefully(child: &mut Child, stdin: &mut Option<ChildStdin>, grace: Duration) {
    // Closing the stdin pipe first signals EOF to cooperative children.
    let had_stdin = stdin.take().is_some();
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let signaled = signal_graceful_shutdown(child.id());
    // In a Windows GUI subsystem process with no attached console,
    // GenerateConsoleCtrlEvent returns 0. Only wait the full graceful timeout
    // when a console/TERM signal actually succeeded; otherwise bound the wait
    // to a short stdin-EOF window (or terminate immediately if no stdin pipe).
    let wait_budget = if signaled {
        grace
    } else if had_stdin {
        grace.min(Duration::from_millis(300))
    } else {
        Duration::ZERO
    };
    if !wait_budget.is_zero() {
        let deadline = Instant::now() + wait_budget;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) if Instant::now() >= deadline => break,
                Ok(None) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct StartFailure {
    message: String,
    port_bind_error: bool,
}

fn is_port_bind_diagnostic(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("already in use")
        || lower.contains("addrinuse")
        || lower.contains("failed to bind")
        || lower.contains("cannot assign requested address")
}

fn log_indicates_port_bind_error(log_path: &Path) -> bool {
    fs::read_to_string(log_path)
        .map(|content| {
            content.contains("Saved Host port is already in use")
                || content.contains("Local Host could not bind its loopback address")
        })
        .unwrap_or(false)
}

fn force_kill_pid(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = pid;
    }
}

impl Host {
    fn from_running(
        mut child: Child,
        stdin: Option<ChildStdin>,
        #[cfg(windows)] job: std::os::windows::io::OwnedHandle,
    ) -> Self {
        let pid = child.id();
        let exited = Arc::new(AtomicBool::new(false));
        let exit_notify = Arc::new((Mutex::new(false), Condvar::new()));
        let (exit_tx, exit_rx) = mpsc::sync_channel(1);
        let exited_bg = Arc::clone(&exited);
        let notify_bg = Arc::clone(&exit_notify);
        let wait_handle = thread::spawn(move || {
            let _ = child.wait();
            exited_bg.store(true, Ordering::Release);
            let (lock, cvar) = &*notify_bg;
            if let Ok(mut done) = lock.lock() {
                *done = true;
            }
            cvar.notify_all();
            let _ = exit_tx.send(());
        });
        Self {
            pid,
            stdin,
            exited,
            exit_notify,
            exit_rx: Some(exit_rx),
            wait_handle: Some(wait_handle),
            #[cfg(windows)]
            job: Some(job),
        }
    }

    pub fn take_exit_rx(&mut self) -> Option<mpsc::Receiver<()>> {
        self.exit_rx.take()
    }

    pub fn stop(&mut self) {
        let had_stdin = self.stdin.take().is_some();
        if !self.exited.load(Ordering::Acquire) {
            let signaled = signal_graceful_shutdown(self.pid);
            let wait_budget = if signaled {
                GRACEFUL_STOP_TIMEOUT
            } else if had_stdin {
                GRACEFUL_STOP_TIMEOUT.min(Duration::from_millis(300))
            } else {
                Duration::ZERO
            };
            if !wait_budget.is_zero() {
                let (lock, cvar) = &*self.exit_notify;
                if let Ok(guard) = lock.lock() {
                    let _ = cvar.wait_timeout_while(guard, wait_budget, |done| !*done);
                }
            }
            if !self.exited.load(Ordering::Acquire) {
                #[cfg(windows)]
                {
                    // Dropping the Job Object (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) terminates the tree.
                    let _ = self.job.take();
                }
                force_kill_pid(self.pid);
            }
        }
        #[cfg(windows)]
        {
            let _ = self.job.take();
        }
        if let Some(handle) = self.wait_handle.take() {
            let _ = handle.join();
        }
    }

    pub fn start(
        resources: &Path,
        data: &Path,
        workspace: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(Self, Url)>, String> {
        if is_cancelled() {
            return Ok(None);
        }
        fs::create_dir_all(data)
            .and_then(|_| fs::create_dir_all(workspace))
            .map_err(|_| crate::native::label("hostStartFailed").to_string())?;
        let port_file = data.join("host-port");
        let (saved_port, target_port) =
            choose_bind_port_until(&port_file, Duration::from_millis(1500), is_cancelled);
        if is_cancelled() {
            return Ok(None);
        }
        let started = match Self::spawn_and_handshake(
            resources,
            data,
            workspace,
            target_port,
            is_cancelled,
        ) {
            Ok(started) => started,
            Err(failure) if target_port != 0 && failure.port_bind_error && !is_cancelled() => {
                Self::spawn_and_handshake(resources, data, workspace, 0, is_cancelled)
                    .map_err(|e| e.message)?
            }
            Err(failure) => return Err(failure.message),
        };
        let Some((host, origin)) = started else {
            return Ok(None);
        };
        let bound_port = origin.port().unwrap();
        if bound_port != saved_port || read_port(&port_file).ok() != Some(bound_port) {
            if let Err(err) = write_port_atomic(&port_file, bound_port) {
                eprintln!(
                    "[nola-desktop] warning: could not persist host port {bound_port}: {err}"
                );
            }
        }
        Ok(Some((host, origin)))
    }

    fn spawn_and_handshake(
        resources: &Path,
        data: &Path,
        workspace: &Path,
        port: u16,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(Self, Url)>, StartFailure> {
        let log_path = data.join("host-startup.log");
        // Truncate/create synchronously before any failure recording or background stderr capture.
        let _ = fs::File::create(&log_path);
        let bin = resources.join("bin");
        let mut command = Command::new(bin.join("nola.exe"));
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(
                &mut command,
                CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
            );
        }
        let native_bytes = fs::read(resources.join("native-runtime.json")).map_err(|e| {
            record_startup_outcome(
                &log_path,
                &format!("Startup failed: missing native-runtime.json ({:?})", e.kind()),
            );
            StartFailure {
                message: crate::native::label("hostRuntimeMissing").to_string(),
                port_bind_error: false,
            }
        })?;
        let native: Value = serde_json::from_slice(&native_bytes).map_err(|_| {
            record_startup_outcome(
                &log_path,
                "Startup failed: native-runtime.json is malformed",
            );
            StartFailure {
                message: crate::native::label("hostRuntimeMissing").to_string(),
                port_bind_error: false,
            }
        })?;
        let raw_backend = native["backend"].as_str().ok_or_else(|| {
            record_startup_outcome(
                &log_path,
                "Startup failed: native-runtime.json is missing inference backend",
            );
            StartFailure {
                message: crate::native::label("hostRuntimeMissing").to_string(),
                port_bind_error: false,
            }
        })?;
        let backend = canonical_backend(raw_backend).unwrap_or("cpu");
        let update_target = update_target_for_backend(std::env::consts::ARCH, backend);
        if std::env::var_os("NOLA_DB_PATH").is_none() {
            command.env("NOLA_DB_PATH", data.join("nola-v2.db"));
        }
        let mut child = command
            .args([
                "web",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--web-root",
            ])
            .arg(resources.join("web"))
            .arg("--json")
            .current_dir(workspace)
            .env("NOLA_LLAMA_SERVER", bin.join("llama-server.exe"))
            .env("NOLA_LLAMA_BACKEND", backend)
            .env("NOLA_DESKTOP_PLATFORM", "windows")
            .env("NOLA_UPDATE_TARGET", update_target)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                record_startup_outcome(
                    &log_path,
                    &format!("Startup failed: could not launch packaged Host ({:?})", e.kind()),
                );
                StartFailure {
                    message: crate::native::label("hostLaunchFailed").to_string(),
                    port_bind_error: false,
                }
            })?;
        #[cfg(windows)]
        let job = own_tree(&mut child).map_err(|e| {
            record_startup_outcome(
                &log_path,
                &format!("Startup failed: could not supervise Host ({:?})", e.kind()),
            );
            StartFailure {
                message: crate::native::label("hostSupervisionFailed").to_string(),
                port_bind_error: false,
            }
        })?;
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        // The first line contains a credential. Parse it only in native memory and drain the pipe.
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            let value = reader
                .by_ref()
                .take(65537)
                .read_until(b'\n', &mut bytes)
                .ok()
                .filter(|n| *n <= 65536)
                .and_then(|_| handshake(&bytes, port));
            let _ = tx.send(value);
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
        let startup_complete = Arc::new(AtomicBool::new(false));
        let port_bind_seen = Arc::new(AtomicBool::new(false));
        let diag_complete = Arc::clone(&startup_complete);
        let diag_port_bind = Arc::clone(&port_bind_seen);
        let diag_log = log_path.clone();
        thread::spawn(move || capture_diagnostics(stderr, diag_log, diag_complete, diag_port_bind));
        let deadline = Instant::now() + Duration::from_secs(45);
        let origin = loop {
            if is_cancelled() {
                startup_complete.store(true, Ordering::Release);
                stop_child_gracefully(&mut child, &mut stdin, GRACEFUL_STOP_TIMEOUT);
                return Ok(None);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                startup_complete.store(true, Ordering::Release);
                stop_child_gracefully(&mut child, &mut stdin, GRACEFUL_STOP_TIMEOUT);
                record_startup_outcome(
                    &log_path,
                    "Startup failed: timed out waiting for Host startup handshake",
                );
                return Err(StartFailure {
                    message: crate::native::label("hostStartFailed").into(),
                    port_bind_error: false,
                });
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(Some(origin)) => {
                    startup_complete.store(true, Ordering::Release);
                    break origin;
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // Give the stderr reader a brief moment to record final bind diagnostics before closing.
                    thread::sleep(Duration::from_millis(50));
                    startup_complete.store(true, Ordering::Release);
                    let outcome = match child.try_wait() {
                        Ok(Some(status)) => match status.code() {
                            Some(code) => {
                                format!(
                                    "Startup failed: Host exited with code {code} before handshake"
                                )
                            }
                            None => "Startup failed: Host terminated before handshake".to_string(),
                        },
                        _ => {
                            "Startup failed: Host closed stdout without a valid handshake"
                                .to_string()
                        }
                    };
                    stop_child_gracefully(&mut child, &mut stdin, GRACEFUL_STOP_TIMEOUT);
                    record_startup_outcome(&log_path, &outcome);
                    let is_port_err = port_bind_seen.load(Ordering::Acquire)
                        || log_indicates_port_bind_error(&log_path);
                    return Err(StartFailure {
                        message: crate::native::label("hostStartFailed").into(),
                        port_bind_error: is_port_err,
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        };
        let host = Host::from_running(
            child,
            stdin,
            #[cfg(windows)]
            job,
        );
        Ok(Some((host, origin)))
    }
}

fn classify_diagnostic_line(line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    if lower.contains("incompatible") {
        Some("Local data format is incompatible")
    } else if lower.contains("already in use") || lower.contains("addrinuse") {
        Some("Saved Host port is already in use")
    } else if line.contains("Application Service") {
        Some("Local Application Service failed to start or respond")
    } else if lower.contains("denied") || lower.contains("permissiondenied") {
        Some("Local resource access was denied")
    } else if lower.contains("panicked") || lower.contains("panic") {
        Some("Local Host terminated due to an internal panic")
    } else if lower.contains("sqlite") || lower.contains("database") {
        Some("Local database could not be opened")
    } else if lower.contains("web-root")
        || lower.contains("web root")
        || lower.contains("not found")
        || lower.contains("no such file")
    {
        Some("Required packaged resource was not found")
    } else if lower.contains("failed to bind") || lower.contains("cannot assign requested address") {
        Some("Local Host could not bind its loopback address")
    } else {
        None
    }
}

fn record_startup_outcome(path: &Path, outcome: &str) {
    let current_len = fs::metadata(path).map(|meta| meta.len() as usize).unwrap_or(0);
    if current_len + outcome.len() + 1 > MAX_DIAGNOSTIC_LOG_BYTES {
        return;
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{outcome}");
    }
}

fn capture_diagnostics(
    stderr: impl Read,
    path: PathBuf,
    startup_complete: Arc<AtomicBool>,
    port_bind_seen: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stderr);
    if startup_complete.load(Ordering::Acquire) {
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
        return;
    }
    // Persist only known startup failure categories, never raw process output.
    // Open in append mode so we never truncate a startup outcome written synchronously.
    let mut log = fs::OpenOptions::new().create(true).append(true).open(&path).ok();
    let mut bytes_written = fs::metadata(&path).map(|meta| meta.len() as usize).unwrap_or(0);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if startup_complete.load(Ordering::Acquire) {
            // Release the file handle once startup finishes and drain remaining stderr to sink.
            drop(log.take());
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
            break;
        }
        if is_port_bind_diagnostic(&line) {
            port_bind_seen.store(true, Ordering::Release);
        }
        let Some(category) = classify_diagnostic_line(&line) else {
            continue;
        };
        let needed = category.len() + 1;
        if bytes_written + needed > MAX_DIAGNOSTIC_LOG_BYTES {
            log = None;
            continue;
        }
        if let Some(file) = &mut log {
            if writeln!(file, "{category}").is_ok() {
                bytes_written += needed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_the_owning_childs_loopback_origin() {
        for (origin, valid) in [
            ("http://127.0.0.1:5010", true),
            ("http://127.0.0.1:5009", false),
            ("http://user@127.0.0.1:5010", false),
            ("http://example.org:5010", false),
        ] {
            let frame = serde_json::json!({"origin":origin,"loopback":true,"type":"server.started","protocol_version":1});
            assert_eq!(
                handshake(frame.to_string().as_bytes(), 5010).is_some(),
                valid
            );
        }
    }

    #[test]
    fn validates_update_target_backend() {
        assert_eq!(
            update_target_for_backend("x86_64", "cpu"),
            "windows-x86_64-cpu"
        );
        assert_eq!(
            update_target_for_backend("x86_64", "vulkan"),
            "windows-x86_64-vulkan"
        );
        assert_eq!(
            update_target_for_backend("x86_64", "cuda"),
            "windows-x86_64-cuda"
        );
        assert_eq!(
            update_target_for_backend("x86_64", "external"),
            "windows-x86_64-cpu"
        );
        assert_eq!(
            update_target_for_backend("aarch64", "vulkan"),
            "windows-aarch64-cpu"
        );
    }

    #[test]
    fn diagnostics_are_bounded_and_stop_writing_after_startup() {
        let dir = std::env::temp_dir().join(format!(
            "nola-host-diag-{}-{}",
            std::process::id(),
            PORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("host-startup.log");
        let _ = fs::File::create(&log_path).unwrap();

        let sample = "thread 'main' panicked at foo\nSQLITE error: locked\n";
        let complete = Arc::new(AtomicBool::new(false));
        let port_bind = Arc::new(AtomicBool::new(false));
        capture_diagnostics(
            sample.as_bytes(),
            log_path.clone(),
            Arc::clone(&complete),
            Arc::clone(&port_bind),
        );
        let content = fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("Local Host terminated due to an internal panic"));
        assert!(content.contains("Local database could not be opened"));
        assert!(!port_bind.load(Ordering::Acquire));

        // When startup is already complete, existing log is neither truncated nor appended.
        complete.store(true, Ordering::Release);
        capture_diagnostics(
            "access denied\n".as_bytes(),
            log_path.clone(),
            complete,
            Arc::clone(&port_bind),
        );
        let after_complete = fs::read_to_string(&log_path).unwrap();
        assert_eq!(after_complete, content);
        assert!(!after_complete.contains("Local resource access was denied"));

        // Outcome recording ensures non-empty diagnostics on failure.
        record_startup_outcome(&log_path, "Startup failed: timed out");
        assert!(fs::read_to_string(&log_path)
            .unwrap()
            .contains("Startup failed: timed out"));

        // Port bind diagnostics set the retryable flag.
        let bind_log = dir.join("bind-startup.log");
        let _ = fs::File::create(&bind_log).unwrap();
        let bind_complete = Arc::new(AtomicBool::new(false));
        let bind_seen = Arc::new(AtomicBool::new(false));
        capture_diagnostics(
            "failed to bind 127.0.0.1:28420: AddrInUse\n".as_bytes(),
            bind_log.clone(),
            bind_complete,
            Arc::clone(&bind_seen),
        );
        assert!(bind_seen.load(Ordering::Acquire));
        assert!(log_indicates_port_bind_error(&bind_log));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stop_child_gracefully_waits_for_clean_exit_and_kills_hung_process() {
        let mut cooperative = Command::new("sh")
            .args(["-c", "trap 'exit 0' TERM; while true; do sleep 1; done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = cooperative.stdin.take();
        stop_child_gracefully(&mut cooperative, &mut stdin, Duration::from_millis(1500));
        assert!(matches!(cooperative.try_wait(), Ok(Some(_))));

        let mut stubborn = Command::new("sh")
            .args(["-c", "trap '' TERM; while true; do sleep 1; done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = stubborn.stdin.take();
        stop_child_gracefully(&mut stubborn, &mut stdin, Duration::from_millis(200));
        assert!(matches!(stubborn.try_wait(), Ok(Some(_))));
    }

    #[test]
    fn waits_for_pinned_port_release_before_failing() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(wait_for_port_available(port, Duration::from_millis(200)).is_err());
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(listener);
        });
        assert!(wait_for_port_available(port, Duration::from_millis(1500)).is_ok());
        releaser.join().unwrap();
    }

    #[test]
    fn write_port_atomic_creates_and_replaces_without_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "nola-host-port-atomic-{}-{}",
            std::process::id(),
            PORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let port_file = dir.join("host-port");
        write_port_atomic(&port_file, 28_501).unwrap();
        assert_eq!(read_port(&port_file).unwrap(), 28_501);
        write_port_atomic(&port_file, 28_502).unwrap();
        assert_eq!(read_port(&port_file).unwrap(), 28_502);
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["host-port".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn choose_bind_port_rebinds_when_saved_port_is_occupied_or_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "nola-host-port-rebind-{}-{}",
            std::process::id(),
            PORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let port_file = dir.join("host-port");

        let occupied = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let occupied_port = occupied.local_addr().unwrap().port();
        write_port_atomic(&port_file, occupied_port).unwrap();
        let (saved, target) = choose_bind_port(&port_file, Duration::from_millis(100));
        assert_eq!(saved, occupied_port);
        assert_ne!(target, occupied_port);
        assert!(target == 0 || (PREFERRED_PORT_START..PREFERRED_PORT_START + PREFERRED_PORT_SPAN).contains(&target));
        drop(occupied);

        fs::write(&port_file, "").unwrap();
        let (saved_empty, target_empty) = choose_bind_port(&port_file, Duration::from_millis(100));
        assert_eq!(saved_empty, 0);
        assert!(target_empty == 0 || (PREFERRED_PORT_START..PREFERRED_PORT_START + PREFERRED_PORT_SPAN).contains(&target_empty));

        let _ = fs::remove_dir_all(&dir);
    }
}
