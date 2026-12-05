// SPDX-License-Identifier: Apache-2.0
//! Local Models hardware probe, engine runtime process manager, recommendations,
//! and Harness Plugins / Desktop Plugin Pages catalog.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_store::Store;
use nola_tools::{path_within_workspace, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, CapabilityDomain, LocalModelRecord, McpServerConfig, McpTransport,
    PluginRecord, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::ModulesSuite;

const MAX_PROBE_BODY_BYTES: u64 = 256 * 1024;
const MAX_PLUGIN_HTML_BYTES: usize = 512 * 1024;
const MAX_PLUGIN_STAGED_FILES: usize = 64;
const MAX_PLUGIN_STAGED_FILE_BYTES: u64 = 4 * 1024 * 1024;
const KV_MODEL_DOWNLOAD_STATUS: &str = "local_model_download_status";

pub const KIND_LOCAL_MODEL: &str = "local_model";
pub const KIND_PLUGIN: &str = "plugin";

/// Probe real host hardware specs (OS, arch, CPU, cores, RAM, free disk, GPU).
/// Matches both native diagnostics and `LocalModelSearch.svelte` (`LocalHardware`).
pub fn probe_hardware() -> Value {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let cpu_model = detect_cpu_model();
    let (memory_bytes, available_memory_bytes) = detect_memory_bytes();
    let free_disk_bytes = detect_free_disk_bytes();
    let (gpu_name, gpu_memory_bytes, unified_memory) = detect_gpu(memory_bytes);

    json!({
        "os": os,
        "arch": arch,
        "cpu": cpu_model,
        "cores": cpu_cores,
        "cpu_cores": cpu_cores,
        "memoryBytes": memory_bytes,
        "availableMemoryBytes": available_memory_bytes,
        "freeDiskBytes": free_disk_bytes,
        "gpu": gpu_name,
        "gpuMemoryBytes": gpu_memory_bytes,
        "unifiedMemory": unified_memory
    })
}

fn detect_cpu_model() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(raw) = fs::read_to_string("/proc/cpuinfo") {
            for line in raw.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim();
                    if key == "model name" || key == "Hardware" || key == "Processor" {
                        let val = v.trim();
                        if !val.is_empty() {
                            return Some(val.to_string());
                        }
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    Some(format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))
}

fn detect_memory_bytes() -> (Option<u64>, Option<u64>) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(raw) = fs::read_to_string("/proc/meminfo") {
            let mut total_kib: Option<u64> = None;
            let mut avail_kib: Option<u64> = None;
            for line in raw.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    total_kib = rest
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u64>().ok());
                } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                    avail_kib = rest
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u64>().ok());
                }
            }
            return (
                total_kib.map(|k| k.saturating_mul(1024)),
                avail_kib.map(|k| k.saturating_mul(1024)),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let total = Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
        return (total, total);
    }
    #[allow(unreachable_code)]
    (None, None)
}

fn detect_free_disk_bytes() -> Option<u64> {
    #[cfg(unix)]
    {
        let out = Command::new("df")
            .args(["-P", "-k", "."])
            .env("LC_ALL", "C")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let data_line = stdout.lines().skip(1).find(|l| !l.trim().is_empty())?;
        let cols: Vec<&str> = data_line.split_whitespace().collect();
        // Standard POSIX `df -k`: Filesystem 1024-blocks Used Available Capacity Mounted
        if cols.len() >= 4 {
            if let Ok(avail_kib) = cols[3].parse::<u64>() {
                return Some(avail_kib.saturating_mul(1024));
            }
        }
    }
    None
}

fn detect_gpu(total_memory_bytes: Option<u64>) -> (Option<String>, Option<u64>, bool) {
    if let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = stdout.lines().find(|l| !l.trim().is_empty()) {
                let mut parts = first.split(',');
                let name = parts.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let vram_mib = parts
                    .next()
                    .and_then(|s| s.trim().parse::<u64>().ok());
                if name.is_some() {
                    return (
                        name,
                        vram_mib.map(|m| m.saturating_mul(1024 * 1024)),
                        false,
                    );
                }
            }
        }
    }
    if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" {
        return (Some("Apple Silicon GPU".into()), total_memory_bytes, true);
    }
    (None, None, false)
}

/// Locate an executable binary by explicit path or searching `PATH`.
pub fn find_binary_on_path(binary: &str) -> Option<PathBuf> {
    let trimmed = binary.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = Path::new(trimmed);
    if candidate.components().count() > 1 {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let direct = dir.join(trimmed);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            let with_exe = dir.join(format!("{trimmed}.exe"));
            if is_executable_file(&with_exe) {
                return Some(with_exe);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Truthfully probe whether a local inference engine binary is installed and ready.
/// NEVER fakes `ready: true` when the binary is absent.
pub fn probe_engine_status(engine: &str) -> Value {
    let norm = engine.trim().to_ascii_lowercase();
    let backend_env = std::env::var("NOLA_LLAMA_BACKEND")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (canonical_engine, env_override, bin_candidates, guide_url, default_backend): (
        &str,
        Option<String>,
        &[&str],
        Option<&str>,
        &str,
    ) = match norm.as_str() {
        "llama.cpp" | "llama-server" | "llama" => (
            "llama.cpp",
            std::env::var("NOLA_LLAMA_SERVER").ok(),
            &["llama-server"],
            Some("https://github.com/ggml-org/llama.cpp"),
            if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" {
                "metal"
            } else {
                "cpu"
            },
        ),
        "ollama" => (
            "ollama",
            std::env::var("NOLA_OLLAMA_BIN").ok(),
            &["ollama"],
            None,
            "ollama",
        ),
        "vllm" => (
            "vllm",
            std::env::var("NOLA_VLLM_BIN").ok(),
            &["vllm"],
            Some("https://docs.vllm.ai/en/latest/getting_started/installation.html"),
            "cuda",
        ),
        "mlx" | "mlx_lm" | "mlx_lm.server" => (
            "mlx",
            std::env::var("NOLA_MLX_SERVER").ok(),
            &["mlx_lm.server"],
            None,
            "metal",
        ),
        "lmstudio" | "lm-studio" | "lm_studio" | "lms" => (
            "lmstudio",
            std::env::var("NOLA_LMSTUDIO_BIN").ok(),
            &["lms"],
            Some("https://lmstudio.ai/download"),
            "lmstudio",
        ),
        _ => (
            engine.trim(),
            None,
            &[],
            None,
            "unknown",
        ),
    };

    let mut binary_path: Option<PathBuf> = None;
    if let Some(raw) = env_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        binary_path = find_binary_on_path(raw);
    }
    if binary_path.is_none() {
        for cand in bin_candidates {
            if let Some(found) = find_binary_on_path(cand) {
                binary_path = Some(found);
                break;
            }
        }
    }

    let mut lmstudio_endpoint: Option<String> = None;
    let mut lmstudio_reachable = false;
    if canonical_engine == "lmstudio" {
        let ep = std::env::var("NOLA_LMSTUDIO_ENDPOINT")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:1234/v1".to_string());
        let probe_url = format!("{ep}/models");
        if let Ok(parsed) = Url::parse(&probe_url) {
            let is_loopback = match parsed.host() {
                Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
                Some(Host::Ipv4(v4)) => v4.is_loopback(),
                Some(Host::Ipv6(v6)) => v6.is_loopback(),
                None => false,
            };
            if is_loopback {
                if let Ok(resp) = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_millis(400))
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .and_then(|c| c.get(parsed).send())
                {
                    if resp.status().is_success() {
                        lmstudio_reachable = true;
                    }
                }
            }
        }
        lmstudio_endpoint = Some(ep);
    }

    let ready = binary_path.is_some() || lmstudio_reachable;
    let backend = if canonical_engine == "llama.cpp" {
        backend_env.unwrap_or_else(|| default_backend.to_string())
    } else {
        default_backend.to_string()
    };
    let can_install = matches!(
        canonical_engine,
        "llama.cpp" | "ollama" | "vllm" | "mlx" | "lmstudio"
    );
    let message = match &binary_path {
        Some(p) => format!("{canonical_engine} ready at {}", p.display()),
        None if lmstudio_reachable => format!(
            "lmstudio server reachable at {}",
            lmstudio_endpoint.as_deref().unwrap_or("http://127.0.0.1:1234/v1")
        ),
        None if bin_candidates.is_empty() => format!("unsupported local model engine '{engine}'"),
        None => format!(
            "{canonical_engine} binary ({}) not found on PATH",
            bin_candidates.join(" / ")
        ),
    };

    let reason = if ready {
        "ready"
    } else if bin_candidates.is_empty() {
        "unsupported"
    } else if env_override
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
    {
        "invalid_override"
    } else if canonical_engine == "lmstudio" && !lmstudio_reachable {
        "not_running"
    } else {
        "binary_not_found"
    };

    json!({
        "engine": canonical_engine,
        "ready": ready,
        "binaryPath": binary_path.map(|p| p.display().to_string()),
        "endpoint": lmstudio_endpoint,
        "serverReachable": lmstudio_reachable,
        "backend": backend,
        "canInstall": can_install,
        "guideUrl": guide_url,
        "reason": reason,
        "message": message
    })
}

struct RunningLocalModel {
    id: String,
    engine: String,
    model: String,
    port: u16,
    endpoint: String,
    binary_path: String,
    started_at_ms: i64,
    child: Child,
    local_inference: bool,
}

/// Manages local inference server child processes (`llama-server`, `ollama`, `vllm`, `mlx_lm.server`).
pub struct LocalModelProcessManager {
    processes: Mutex<BTreeMap<String, RunningLocalModel>>,
}

fn local_inference_launch(engine: &str, weights: &Path, args: &[String]) -> bool {
    if !weights.exists() { return false; }
    match engine {
        "llama.cpp" => {
            if std::env::var_os("LLAMA_ARG_RPC").is_some() { return false; }
            let mut flags = args.iter();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--flash-attn" | "-fa" => {}
                    "--ctx-size" | "-c" | "--n-gpu-layers" | "-ngl" | "--threads" | "-t" | "--batch-size" | "-b"
                        if flags.next().is_some_and(|v| v.parse::<u64>().is_ok()) => {}
                    _ => return false,
                }
            }
            true
        }
        "vllm" => args.is_empty() && std::env::var_os("RAY_ADDRESS").is_none(),
        "mlx" => args.is_empty(),
        _ => false,
    }
}

fn owns_loopback_listener(pid: u32, port: u16) -> bool {
    #[cfg(unix)]
    {
        let Some(lsof) = ["/usr/sbin/lsof", "/usr/bin/lsof", "/sbin/lsof"]
            .into_iter()
            .find(|p| Path::new(p).is_file())
        else {
            return false;
        };
        let result = Command::new(lsof)
            .args([
                "-nP",
                "-a",
                "-p",
                &pid.to_string(),
                &format!("-iTCP@127.0.0.1:{port}"),
                "-sTCP:LISTEN",
                "-Fp",
            ])
            .output();
        result.is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|p| p == format!("p{pid}"))
        })
    }
    #[cfg(windows)]
    {
        let Some(root) = std::env::var_os("SystemRoot") else {
            return false;
        };
        let result = Command::new(Path::new(&root).join("System32/netstat.exe"))
            .args(["-ano", "-p", "tcp"])
            .output();
        result.is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).lines().any(|line| {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    fields.len() == 5
                        && fields[0] == "TCP"
                        && fields[1] == format!("127.0.0.1:{port}")
                        && fields[3] == "LISTENING"
                        && fields[4] == pid.to_string()
                })
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

impl Default for LocalModelProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

const MAX_MODEL_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024 * 1024;

fn effective_model_download_cap(expected_bytes: Option<u64>) -> u64 {
    expected_bytes
        .filter(|&b| b > 0)
        .map(|b| b.min(MAX_MODEL_DOWNLOAD_BYTES))
        .unwrap_or(MAX_MODEL_DOWNLOAD_BYTES)
}

fn validate_local_model_extra_args(extra_args: &[String]) -> Result<(), String> {
    for raw in extra_args {
        let arg = raw.trim();
        let blocked = arg == "--host"
            || arg.starts_with("--host=")
            || arg == "-H"
            || arg.starts_with("-H=")
            || (arg.len() > 2 && arg.starts_with("-H"))
            || arg == "--port"
            || arg.starts_with("--port=")
            || arg == "-p"
            || arg.starts_with("-p=")
            || (arg.len() > 2
                && arg.starts_with("-p")
                && arg[2..].chars().all(|c| c.is_ascii_digit()));
        if blocked {
            return Err(format!(
                "extra_args cannot override loopback host/port flag '{arg}'"
            ));
        }
    }
    Ok(())
}

impl LocalModelProcessManager {
    pub fn new() -> Self {
        Self {
            processes: Mutex::new(BTreeMap::new()),
        }
    }

    /// Global singleton process manager shared by CLI/Web/Daemon hosts.
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<LocalModelProcessManager> = OnceLock::new();
        GLOBAL.get_or_init(LocalModelProcessManager::new)
    }

    /// Only attest an inference process Nola started, still listening on the requested socket.
    /// A localhost relay, externally managed service, or cloud-capable Ollama route stays external.
    pub fn verifies_local_route(route: &nola_types::ModelRouteConfig) -> bool {
        if !matches!(
            route.protocol,
            nola_types::ModelProtocol::OpenAiChat | nola_types::ModelProtocol::OpenAiResponses
        ) {
            return false;
        }
        let Ok(url) = Url::parse(&route.endpoint) else {
            return false;
        };
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
            || url.query().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return false;
        }
        let Some(port) = url.port_or_known_default() else {
            return false;
        };
        let manager = Self::global();
        let Ok(mut processes) = manager.processes.lock() else {
            return false;
        };
        processes.values_mut().any(|entry| {
            entry.port == port
                && entry.local_inference
                && matches!(entry.child.try_wait(), Ok(None))
                && owns_loopback_listener(entry.child.id(), port)
        })
    }

    /// Build `llama-server` CLI flags from persisted local model `parameters`
    /// (`contextTokens`, `gpuLayers`, `threads`, `batchSize`, `flashAttention`),
    /// skipping any flag already supplied in `existing_args`.
    pub fn llama_server_args_from_parameters(
        params: &Value,
        existing_args: &[String],
    ) -> Vec<String> {
        let Some(obj) = params.as_object() else {
            return Vec::new();
        };
        let has_flag = |names: &[&str]| -> bool {
            existing_args.iter().any(|arg| {
                names
                    .iter()
                    .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
            })
        };
        let mut out = Vec::new();
        if !has_flag(&["--ctx-size", "-c"]) {
            if let Some(ctx) = obj
                .get("contextTokens")
                .or_else(|| obj.get("context_tokens"))
                .or_else(|| obj.get("ctxSize"))
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
            {
                out.push("--ctx-size".to_string());
                out.push(ctx.to_string());
            }
        }
        if !has_flag(&["--n-gpu-layers", "-ngl"]) {
            if let Some(ngl) = obj
                .get("gpuLayers")
                .or_else(|| obj.get("gpu_layers"))
                .and_then(|v| v.as_i64())
                .filter(|&n| n >= 0)
            {
                out.push("--n-gpu-layers".to_string());
                out.push(ngl.to_string());
            }
        }
        if !has_flag(&["--threads", "-t"]) {
            if let Some(threads) = obj
                .get("threads")
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
            {
                out.push("--threads".to_string());
                out.push(threads.to_string());
            }
        }
        if !has_flag(&["--batch-size", "-b"]) {
            if let Some(batch) = obj
                .get("batchSize")
                .or_else(|| obj.get("batch_size"))
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
            {
                out.push("--batch-size".to_string());
                out.push(batch.to_string());
            }
        }
        if !has_flag(&["--flash-attn", "-fa"])
            && obj
                .get("flashAttention")
                .or_else(|| obj.get("flash_attention"))
                .and_then(|v| v.as_bool())
                == Some(true)
        {
            out.push("--flash-attn".to_string());
        }
        out
    }

    pub fn start_local_model(
        &self,
        id: &str,
        engine: &str,
        model_path: &str,
        port: u16,
        extra_args: &[String],
    ) -> Result<Value, String> {
        validate_local_model_extra_args(extra_args)?;
        let status = probe_engine_status(engine);
        let ready = status.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
        let Some(binary_path) = status
            .get("binaryPath")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
        else {
            return Err(status
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("local model engine binary not found")
                .to_string());
        };
        if !ready {
            return Err(format!("local model engine '{engine}' is not ready"));
        }
        let model_trimmed = model_path.trim();
        if model_trimmed.is_empty() {
            return Err("model_path must not be empty".into());
        }

        let canonical_engine = status
            .get("engine")
            .and_then(|v| v.as_str())
            .unwrap_or(engine);
        let effective_port = if port == 0 { 8081 } else { port };
        let entry_id = if id.trim().is_empty() {
            new_id()
        } else {
            id.trim().to_string()
        };

        // Reap exited entries, kill any existing process with the same `id`, and reject port conflicts
        // BEFORE spawning the new subprocess!
        let mut guard = self
            .processes
            .lock()
            .map_err(|_| "process manager lock poisoned".to_string())?;
        let mut exited_ids = Vec::new();
        for (existing_id, entry) in guard.iter_mut() {
            if matches!(entry.child.try_wait(), Ok(Some(_))) {
                exited_ids.push(existing_id.clone());
            }
        }
        for dead_id in exited_ids {
            guard.remove(&dead_id);
        }
        if let Some(mut old) = guard.remove(&entry_id) {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
        if let Some(conflict) = guard.values().find(|e| e.port == effective_port) {
            return Err(format!(
                "port {effective_port} is already held by running local model '{}'",
                conflict.id
            ));
        }

        let mut cmd = Command::new(&binary_path);
        match canonical_engine {
            "llama.cpp" => {
                cmd.args([
                    "--model",
                    model_trimmed,
                    "--host",
                    "127.0.0.1",
                    "--port",
                    &effective_port.to_string(),
                ]);
            }
            "vllm" => {
                cmd.args([
                    "serve",
                    model_trimmed,
                    "--host",
                    "127.0.0.1",
                    "--port",
                    &effective_port.to_string(),
                ]);
            }
            "mlx" => {
                cmd.args([
                    "--model",
                    model_trimmed,
                    "--host",
                    "127.0.0.1",
                    "--port",
                    &effective_port.to_string(),
                ]);
            }
            "ollama" => {
                cmd.env("OLLAMA_HOST", format!("127.0.0.1:{effective_port}"));
                cmd.arg("serve");
            }
            "lmstudio" => {
                cmd.args(["server", "start", "--port", &effective_port.to_string()]);
            }
            other => {
                return Err(format!("cannot spawn unsupported local engine '{other}'"));
            }
        }
        for arg in extra_args {
            cmd.arg(arg);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn '{binary_path}': {e}"))?;
        let pid = child.id();
        let endpoint = format!("http://127.0.0.1:{effective_port}");
        let started_at_ms = now_ms();

        guard.insert(
            entry_id.clone(),
            RunningLocalModel {
                id: entry_id.clone(),
                engine: canonical_engine.to_string(),
                model: model_trimmed.to_string(),
                port: effective_port,
                endpoint: endpoint.clone(),
                binary_path: binary_path.clone(),
                started_at_ms,
                child,
                local_inference: local_inference_launch(canonical_engine, Path::new(model_trimmed), extra_args),
            },
        );

        Ok(json!({
            "id": entry_id,
            "engine": canonical_engine,
            "model": model_trimmed,
            "port": effective_port,
            "endpoint": endpoint,
            "pid": pid,
            "binaryPath": binary_path,
            "startedAtMs": started_at_ms
        }))
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.processes.lock() {
            for (_, mut proc_entry) in std::mem::take(&mut *guard) {
                let _ = proc_entry.child.kill();
                let _ = proc_entry.child.wait();
            }
        }
    }

    pub fn stop_other_models_on_port(&self, port: u16, except_id: &str) -> Vec<String> {
        let effective_port = if port == 0 { 8081 } else { port };
        let Ok(mut guard) = self.processes.lock() else {
            return Vec::new();
        };
        let to_stop: Vec<String> = guard
            .iter()
            .filter(|(id, entry)| id.as_str() != except_id && entry.port == effective_port)
            .map(|(id, _)| id.clone())
            .collect();
        let mut stopped = Vec::new();
        for id in to_stop {
            if let Some(mut proc_entry) = guard.remove(&id) {
                let _ = proc_entry.child.kill();
                let _ = proc_entry.child.wait();
                stopped.push(id);
            }
        }
        stopped
    }

    pub fn stop_local_model(&self, id: &str) -> Result<Value, String> {
        let mut guard = self
            .processes
            .lock()
            .map_err(|_| "process manager lock poisoned".to_string())?;
        if let Some(mut proc_entry) = guard.remove(id) {
            let _ = proc_entry.child.kill();
            let _ = proc_entry.child.wait();
            Ok(json!({
                "id": id,
                "stopped": true,
                "engine": proc_entry.engine,
                "port": proc_entry.port
            }))
        } else {
            Ok(json!({
                "id": id,
                "stopped": false
            }))
        }
    }

    /// Wait for the same managed process to advertise its usable OpenAI model.
    /// Engines serving several models must identify the configured model by name.
    pub fn wait_for_served_model(&self, id: &str, preferred: &str, timeout: Duration) -> Result<(String, String), String> {
        let process = || {
            let mut entries = self.processes.lock().map_err(|_| "process manager lock poisoned")?;
            let entry = entries.get_mut(id).ok_or("local_model_not_running")?;
            if entry.child.try_wait().map_err(|e| e.to_string())?.is_some() {
                return Err("local_model_stopped".to_owned());
            }
            Ok((entry.child.id(), entry.endpoint.clone()))
        };
        let (pid, endpoint) = process()?;
        let base = format!("{endpoint}/v1");
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + timeout;
        loop {
            if process()?.0 != pid {
                return Err("local_model_stopped".into());
            }
            if let Ok(response) = client.get(format!("{base}/models")).send().and_then(|r| r.error_for_status()) {
                let mut bytes = Vec::new();
                if response.take(MAX_PROBE_BODY_BYTES + 1).read_to_end(&mut bytes).is_ok() && bytes.len() <= MAX_PROBE_BODY_BYTES as usize {
                    if let Ok(catalog) = serde_json::from_slice::<Value>(&bytes) {
                        let models: Vec<&str> = catalog["data"].as_array().into_iter().flatten()
                            .filter_map(|item| item["id"].as_str()).filter(|name| !name.is_empty()).collect();
                        if let Some(name) = models.iter().find(|name| **name == preferred)
                            .or_else(|| (models.len() == 1).then(|| &models[0])) {
                            if process()?.0 == pid { return Ok((base, (*name).to_owned())); }
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err("local_model_not_ready".into());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn list_running_models(&self) -> Vec<Value> {
        let Ok(mut guard) = self.processes.lock() else {
            return Vec::new();
        };
        let mut exited = Vec::new();
        let mut active = Vec::new();
        for (id, entry) in guard.iter_mut() {
            if let Ok(Some(_)) = entry.child.try_wait() {
                exited.push(id.clone());
                continue;
            }
            active.push(json!({
                "id": entry.id,
                "engine": entry.engine,
                "model": entry.model,
                "port": entry.port,
                "endpoint": entry.endpoint,
                "pid": entry.child.id(),
                "binaryPath": entry.binary_path,
                "startedAtMs": entry.started_at_ms
            }));
        }
        for id in exited {
            guard.remove(&id);
        }
        active
    }
}

/// Recommend open-weight local models fitted to the probed hardware memory budget.
/// Returns `{hardware, candidates, recommendationSource}` matching `LocalModelSearch.svelte`.
pub fn recommend_local_models(hardware: &Value) -> Value {
    let unified = hardware
        .get("unifiedMemory")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let budget_bytes = if unified {
        hardware.get("memoryBytes").and_then(|v| v.as_u64())
    } else {
        hardware
            .get("gpuMemoryBytes")
            .and_then(|v| v.as_u64())
            .or_else(|| hardware.get("memoryBytes").and_then(|v| v.as_u64()))
    }
    .unwrap_or(8 * 1024 * 1024 * 1024);

    let device = if unified {
        "unified"
    } else if hardware.get("gpuMemoryBytes").and_then(|v| v.as_u64()).is_some() {
        "gpu"
    } else {
        "cpu"
    };

    let catalog = [
        (
            "Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF",
            "qwen2.5-coder-1.5b-instruct-q4_k_m.gguf",
            1_150_000_000u64,
            2_200_000_000u64,
            32_768u64,
        ),
        (
            "Qwen/Qwen2.5-Coder-7B-Instruct-GGUF",
            "qwen2.5-coder-7b-instruct-q4_k_m.gguf",
            4_700_000_000u64,
            7_200_000_000u64,
            32_768u64,
        ),
        (
            "unsloth/Qwen3-8B-GGUF",
            "Qwen3-8B-UD-Q4_K_XL.gguf",
            5_100_000_000u64,
            8_400_000_000u64,
            131_072u64,
        ),
        (
            "Qwen/Qwen2.5-Coder-14B-Instruct-GGUF",
            "qwen2.5-coder-14b-instruct-q4_k_m.gguf",
            9_000_000_000u64,
            13_500_000_000u64,
            65_536u64,
        ),
        (
            "Qwen/Qwen2.5-Coder-32B-Instruct-GGUF",
            "qwen2.5-coder-32b-instruct-q4_k_m.gguf",
            19_800_000_000u64,
            26_000_000_000u64,
            65_536u64,
        ),
    ];

    let max_fit = (budget_bytes as f64 * 0.85) as u64;
    let mut candidates: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, _, est_mem, _)| *est_mem <= max_fit || *est_mem <= 2_500_000_000)
        .map(|(repo, variant, dl_bytes, est_mem, ctx)| {
            json!({
                "repository": repo,
                "revision": "main",
                "variant": variant,
                "quantized": true,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": ctx,
                "nativeContextTokens": ctx,
                "contextLimitReason": if *ctx >= 131_072 { "target_met" } else { "native_limit" },
                "plan": {
                    "engine": "llama.cpp",
                    "repository": repo,
                    "variant": variant,
                    "quantized": true,
                    "device": device,
                    "files": [{ "path": variant, "bytes": dl_bytes }]
                }
            })
        })
        .collect();

    // Sort largest well-fitting model first
    candidates.reverse();

    json!({
        "hardware": hardware,
        "candidates": candidates,
        "recommendationSource": "catalog"
    })
}

fn is_loopback_parsed_url(parsed: &Url) -> bool {
    match parsed.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(v4)) => v4.is_loopback(),
        Some(Host::Ipv6(v6)) => v6.is_loopback(),
        None => false,
    }
}

fn hub_metadata_client(url: &Url) -> Option<reqwest::blocking::Client> {
    let builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Nola/2.0");
    if is_loopback_parsed_url(url) {
        builder.no_proxy().build().ok()
    } else {
        let (_, host, addrs) =
            nola_tools::web::resolve_and_validate_public_url(url.as_str()).ok()?;
        builder.resolve_to_addrs(&host, &addrs).build().ok()
    }
}

fn standalone_gguf_variant(metadata: &Value, preferred: Option<&str>) -> Option<(String, u64)> {
    metadata
        .get("siblings")?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let path = entry.get("rfilename")?.as_str()?;
            let file = path.rsplit('/').next()?.to_ascii_lowercase();
            let parts: Vec<_> = file.trim_end_matches(".gguf").split('-').collect();
            let sharded = parts.windows(3).any(|s| {
                s[1] == "of"
                    && s[0].bytes().all(|c| c.is_ascii_digit())
                    && s[2].bytes().all(|c| c.is_ascii_digit())
            });
            if !file.ends_with(".gguf")
                || sharded
                || path.split('/').any(|s| {
                    s.is_empty()
                        || s == "."
                        || s == ".."
                        || s.contains(['\\', '?', '#'])
                        || s.chars().any(char::is_control)
                })
                || ["mmproj", "imatrix", "mtp", "projector", "adapter", "draft"]
                    .iter()
                    .any(|s| file.contains(s))
            {
                return None;
            }
            let bytes = entry
                .pointer("/lfs/size")
                .or_else(|| entry.get("size"))?
                .as_u64()?;
            if bytes == 0 {
                return None;
            }
            let rank = if preferred.is_some_and(|name| name.eq_ignore_ascii_case(path)) {
                0
            } else if file.contains("ud-q4_k_xl") {
                1
            } else if file.contains("q4_k_m") {
                2
            } else {
                3
            };
            Some((rank, bytes, path.to_owned()))
        })
        .min()
        .map(|(_, bytes, path)| (path, bytes))
}

/// Resolve model weights from the same hub as the search. Results without complete
/// metadata, including unreachable offline recommendations, have no download plan.
pub fn resolve_hub_gguf_candidates(candidates: &[Value]) -> Vec<Value> {
    let base = std::env::var("NOLA_HF_MIRROR").unwrap_or_else(|_| "https://huggingface.co".into());
    let Ok(base) = Url::parse(base.trim()) else {
        return vec![];
    };
    let Some(client) = hub_metadata_client(&base) else {
        return vec![];
    };
    let resolve = |item: &Value| -> Option<Value> {
        if item.get("offlineFallback").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let repo = item.get("repository")?.as_str()?;
        let (owner, name) = repo.split_once('/')?;
        if [owner, name]
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == ".." || s.contains('/'))
        {
            return None;
        }
        let mut url = base.clone();
        url.path_segments_mut()
            .ok()?
            .pop_if_empty()
            .extend(["api", "models", owner, name, "revision", "main"]);
        url.query_pairs_mut().append_pair("blobs", "true");
        let response = client.get(url).send().ok()?.error_for_status().ok()?;
        let mut buf = Vec::new();
        response
            .take(MAX_PROBE_BODY_BYTES + 1)
            .read_to_end(&mut buf)
            .ok()?;
        if buf.len() > MAX_PROBE_BODY_BYTES as usize {
            return None;
        }
        let metadata: Value = serde_json::from_slice(&buf).ok()?;
        if metadata.get("private").and_then(Value::as_bool) == Some(true)
            || metadata
                .get("gated")
                .is_some_and(|v| !v.is_null() && v != &json!(false))
            || metadata
                .get("pipeline_tag")
                .and_then(Value::as_str)
                .is_some_and(|t| {
                    !matches!(
                        t,
                        "text-generation"
                            | "text2text-generation"
                            | "image-text-to-text"
                            | "any-to-any"
                    )
                })
        {
            return None;
        }
        let revision = metadata.get("sha")?.as_str()?;
        if revision.len() != 40 || !revision.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let (path, bytes) =
            standalone_gguf_variant(&metadata, item.get("variant").and_then(Value::as_str))?;
        let mut download = base.clone();
        download
            .path_segments_mut()
            .ok()?
            .pop_if_empty()
            .extend([owner, name, "resolve", revision])
            .extend(path.split('/'));
        let mut candidate = item.clone();
        candidate["revision"] = json!(revision);
        candidate["variant"] = json!(path);
        candidate["downloadBytes"] = json!(bytes);
        candidate["plan"] = json!({"url":download.as_str(), "expectedBytes":bytes,"files":[{"path":path,"bytes":bytes}]});
        Some(candidate)
    };
    let mut verified = Vec::new();
    for group in candidates.chunks(4) {
        std::thread::scope(|scope| {
            let requests: Vec<_> = group
                .iter()
                .map(|item| scope.spawn(|| resolve(item)))
                .collect();
            verified.extend(requests.into_iter().filter_map(|r| r.join().ok().flatten()));
        });
    }
    verified
}

/// Real HuggingFace / HF-mirror model search (`/api/models?search=...&limit=10`) with
/// graceful offline fallback to hardware-curated recommendations.
pub fn search_hub_models(
    query: &str,
    engine: &str,
    mirror_base: Option<&str>,
) -> Result<Vec<Value>, String> {
    let q = query.trim();
    let eng_norm = engine.trim().to_ascii_lowercase();
    let base_raw = mirror_base
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            std::env::var("NOLA_HF_MIRROR")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "https://huggingface.co".to_string());

    let mut api_url = Url::parse(&format!("{}/api/models", base_raw.trim_end_matches('/')))
        .map_err(|e| format!("invalid hub mirror base URL '{base_raw}': {e}"))?;
    let effective_query = if q.is_empty() {
        match eng_norm.as_str() {
            "mlx" => "mlx",
            "llama.cpp" | "llama" | "lmstudio" => "gguf",
            _ => "qwen",
        }
    } else {
        q
    };
    api_url
        .query_pairs_mut()
        .append_pair("search", effective_query)
        .append_pair("limit", "10");

    if matches!(eng_norm.as_str(), "llama.cpp" | "llama" | "lmstudio") {
        api_url.query_pairs_mut().append_pair("filter", "gguf");
    }

    let live_res: Option<Vec<Value>> = (|| {
        let client = hub_metadata_client(&api_url)?;
        let resp = client.get(api_url.clone()).send().ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let mut buf = Vec::new();
        resp.take(MAX_PROBE_BODY_BYTES).read_to_end(&mut buf).ok()?;
        let arr: Vec<Value> = serde_json::from_slice(&buf).ok()?;
        let mapped: Vec<Value> = arr
            .into_iter()
            .take(10)
            .filter_map(|item| {
                let repo_id = item
                    .get("id")
                    .or_else(|| item.get("modelId"))
                    .and_then(|v| v.as_str())?
                    .to_string();
                let tags: Vec<String> = item
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| t.as_str().map(ToString::to_string))
                            .take(12)
                            .collect()
                    })
                    .unwrap_or_default();
                Some(json!({
                    "id": repo_id,
                    "repository": repo_id,
                    "engine": if eng_norm.is_empty() { "llama.cpp" } else { eng_norm.as_str() },
                    "downloads": item.get("downloads").and_then(|v| v.as_u64()).unwrap_or(0),
                    "likes": item.get("likes").and_then(|v| v.as_u64()).unwrap_or(0),
                    "tags": tags,
                    "url": format!("{}/{}", base_raw.trim_end_matches('/'), repo_id),
                    "source": "huggingface",
                    "offlineFallback": false
                }))
            })
            .collect();
        (!mapped.is_empty()).then_some(mapped)
    })();

    if let Some(items) = live_res {
        return Ok(items);
    }

    // Graceful offline fallback to curated hardware-fitted recommendations
    let hw = probe_hardware();
    let rec = recommend_local_models(&hw);
    let q_lower = q.to_ascii_lowercase();
    let all_candidates = rec
        .get("candidates")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut filtered: Vec<Value> = all_candidates
        .iter()
        .filter(|c| {
            if q_lower.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {}",
                c.get("repository").and_then(|v| v.as_str()).unwrap_or(""),
                c.get("variant").and_then(|v| v.as_str()).unwrap_or("")
            )
            .to_ascii_lowercase();
            q_lower.split_whitespace().any(|tok| hay.contains(tok))
        })
        .cloned()
        .collect();
    if filtered.is_empty() {
        filtered = all_candidates;
    }
    let fallback: Vec<Value> = filtered
        .into_iter()
        .map(|mut c| {
            if let Some(obj) = c.as_object_mut() {
                obj.insert("source".into(), json!("curated_fallback"));
                obj.insert("offlineFallback".into(), json!(true));
                if !eng_norm.is_empty() {
                    obj.insert("engine".into(), json!(eng_norm));
                }
            }
            c
        })
        .collect();
    Ok(fallback)
}

/// Download specification for `ModelDownloadManager::start_download`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadPlan {
    #[serde(default, alias = "download_id")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_download_engine")]
    pub engine: String,
    pub url: String,
    #[serde(alias = "dest_path")]
    pub dest_path: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub quantization: Option<String>,
    #[serde(default, alias = "expected_bytes")]
    pub expected_bytes: Option<u64>,
}

fn default_download_engine() -> String {
    "llama.cpp".into()
}

fn default_download_source() -> String {
    "huggingface".into()
}

fn derive_download_repo_and_source(parsed: &Url, fallback_name: &str) -> (String, String) {
    let host = parsed
        .host_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();
    if host == "modelscope.cn" || host == "www.modelscope.cn" {
        let repo = if segments.len() >= 3 && segments[0].eq_ignore_ascii_case("models") {
            format!("{}/{}", segments[1], segments[2])
        } else {
            fallback_name.to_string()
        };
        return (repo, "modelscope".into());
    }
    let repo = if (host == "huggingface.co"
        || host == "www.huggingface.co"
        || host == "hf-mirror.com")
        && segments.len() >= 2
    {
        format!("{}/{}", segments[0], segments[1])
    } else {
        fallback_name.to_string()
    };
    (repo, "huggingface".into())
}

/// Catalog and artifacts used by the desktop acquisition flow.
pub fn acquisition_models_root(home: &Path) -> PathBuf {
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                return PathBuf::from(value.trim());
            }
        }
    }
    if cfg!(target_os = "macos") {
        home.join("Library/Caches/models")
    } else {
        home.join(".nola/models")
    }
}

fn default_models_dir() -> PathBuf {
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    if let Ok(nola_home) = std::env::var("NOLA_HOME") {
        let trimmed = nola_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("models");
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".nola/models")
}

fn allowed_model_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = ["NOLA_HOME", "HOME", "USERPROFILE"].iter()
        .filter_map(|key| std::env::var(key).ok()).find(|path| !path.trim().is_empty())
    {
        dirs.push(acquisition_models_root(Path::new(home.trim())));
    }
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                dirs.push(PathBuf::from(trimmed));
            }
        }
    }
    if let Ok(nola_home) = std::env::var("NOLA_HOME") {
        let trimmed = nola_home.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed).join("models"));
        }
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed).join(".nola/models"));
        }
    }
    #[cfg(test)]
    {
        dirs.push(std::env::temp_dir());
    }
    if dirs.is_empty() {
        dirs.push(default_models_dir());
    }
    dirs
}

/// Safely join a relative model `filename` (or nested relative path with only normal segments)
/// inside `base_dir`, rejecting `..`, absolute paths, symlinks, symlink escapes, and sensitive paths.
pub fn safe_model_dest_path(base_dir: &Path, filename: &str) -> Result<PathBuf, String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err("model destination filename must not be empty".into());
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute()
        || rel.components().count() == 0
        || rel.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!(
            "unsafe model destination filename '{trimmed}': must be a relative path with normal segments only"
        ));
    }
    let candidate = base_dir.join(rel);
    if crate::data_sources::is_sensitive_local_path(&candidate) {
        return Err(format!(
            "refused sensitive model destination path '{}'",
            candidate.display()
        ));
    }
    if !path_within_workspace(base_dir, &candidate) {
        return Err(format!(
            "model destination '{}' escapes base directory '{}'",
            candidate.display(),
            base_dir.display()
        ));
    }
    let mut cur = base_dir.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "model destination path '{}' traverses a symlink",
                    cur.display()
                ));
            }
        }
    }
    Ok(candidate)
}

fn validate_model_dest_path(dest_trimmed: &str) -> Result<PathBuf, String> {
    if dest_trimmed.is_empty() {
        return Err("dest_path must not be empty".into());
    }
    let raw = Path::new(dest_trimmed);
    if raw
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!(
            "dest_path '{dest_trimmed}' must not contain '..' traversal components"
        ));
    }
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        safe_model_dest_path(&default_models_dir(), dest_trimmed)?
    };
    if crate::data_sources::is_sensitive_local_path(&candidate) {
        return Err(format!(
            "refused sensitive model destination path '{}'",
            candidate.display()
        ));
    }
    let bases = allowed_model_base_dirs();
    let Some(matched_base) = bases
        .iter()
        .find(|base| path_within_workspace(base, &candidate))
    else {
        return Err(format!(
            "dest_path '{}' must reside inside the managed models directory",
            candidate.display()
        ));
    };
    if let Ok(rel) = candidate.strip_prefix(matched_base) {
        let mut cur = matched_base.clone();
        for comp in rel.components() {
            cur.push(comp);
            if let Ok(meta) = fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "dest_path '{}' traverses a symlink",
                        cur.display()
                    ));
                }
            }
        }
    }
    let part = PathBuf::from(format!("{}.part", candidate.display()));
    if let Ok(meta) = fs::symlink_metadata(&part) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "download staging file '{}' must not be a symlink",
                part.display()
            ));
        }
    }
    Ok(candidate)
}

fn validate_download_redirect_target(
    current: &Url,
    location: &str,
) -> Result<(Url, String, Vec<std::net::SocketAddr>), String> {
    let next = current
        .join(location.trim())
        .map_err(|e| format!("invalid redirect Location '{location}': {e}"))?;
    if next.scheme() != "https" {
        return Err(format!(
            "blocked redirect to non-HTTPS URL '{}' (model downloads require https:// on redirects)",
            next
        ));
    }
    nola_tools::web::resolve_and_validate_public_url(next.as_str())
}

/// Live & persisted download state exposed by `ModelDownloadManager`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadState {
    #[serde(default)]
    pub id: String,
    pub download_id: String,
    pub name: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default = "default_download_source")]
    pub source: String,
    pub engine: String,
    pub url: String,
    pub dest_path: String,
    pub part_path: String,
    pub status: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Resumable, SHA-256-verifying background local model downloader.
pub struct ModelDownloadManager {
    cancels: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    latest: Mutex<Option<ModelDownloadState>>,
}

impl Default for ModelDownloadManager {
    fn default() -> Self {
        Self::new()
    }
}

fn compute_percent(downloaded: u64, total: Option<u64>) -> f64 {
    match total {
        Some(t) if t > 0 => ((downloaded as f64 / t as f64) * 100.0).min(100.0),
        _ => 0.0,
    }
}

fn persist_download_state(
    manager_latest: &Mutex<Option<ModelDownloadState>>,
    store: &Store,
    state: &ModelDownloadState,
) {
    if let Ok(mut guard) = manager_latest.lock() {
        *guard = Some(state.clone());
    }
    if let Ok(val) = serde_json::to_value(state) {
        let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &val);
        let _ = store.set_kv(&format!("local_model_download:{}", state.download_id), &val);
    }
}

fn stream_file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("failed to open downloaded file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("failed reading file for SHA-256: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

impl ModelDownloadManager {
    pub fn new() -> Self {
        Self {
            cancels: Mutex::new(BTreeMap::new()),
            latest: Mutex::new(None),
        }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ModelDownloadManager> = OnceLock::new();
        GLOBAL.get_or_init(ModelDownloadManager::new)
    }

    /// Start (or resume via `Range: bytes=<existing>-`) a background local model download.
    /// Verifies HTTPS (or loopback HTTP for local mirrors/tests), streams into `<dest>.part`,
    /// verifies optional SHA-256, atomically renames to `<dest>`, and registers `LocalModelRecord`.
    pub fn start_download(
        &'static self,
        store: &Store,
        plan: ModelDownloadPlan,
    ) -> Result<ModelDownloadState, String> {
        let parsed = Url::parse(plan.url.trim())
            .map_err(|e| format!("invalid model download URL: {e}"))?;
        let is_loopback = is_loopback_parsed_url(&parsed);
        if parsed.scheme() != "https" && !(is_loopback && parsed.scheme() == "http") {
            return Err("model download URL must use https:// (or loopback http://)".into());
        }
        let resolved_remote = if is_loopback {
            None
        } else {
            Some(nola_tools::web::resolve_and_validate_public_url(parsed.as_str())?)
        };

        let dest_trimmed = plan.dest_path.trim();
        let dest_path = validate_model_dest_path(dest_trimmed)?;
        if let Some(parent) = dest_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create download directory: {e}"))?;
            }
        }
        // Re-validate after creating parent directories so no symlink appeared in parent chain.
        let dest_path = validate_model_dest_path(&dest_path.display().to_string())?;
        let part_path = PathBuf::from(format!("{}.part", dest_path.display()));

        let existing_bytes = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let download_id = plan
            .id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(new_id);
        let (repository, source) = derive_download_repo_and_source(&parsed, &plan.name);
        let started_at_ms = now_ms();
        let initial_state = ModelDownloadState {
            id: download_id.clone(),
            download_id: download_id.clone(),
            name: plan.name.clone(),
            repository,
            source,
            engine: plan.engine.clone(),
            url: plan.url.clone(),
            dest_path: dest_path.display().to_string(),
            part_path: part_path.display().to_string(),
            status: "downloading".into(),
            downloaded_bytes: existing_bytes,
            total_bytes: plan.expected_bytes,
            percent: compute_percent(existing_bytes, plan.expected_bytes),
            sha256: plan.sha256.clone(),
            error: None,
            model_id: None,
            started_at_ms,
            updated_at_ms: started_at_ms,
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.cancels.lock() {
            guard.insert(download_id.clone(), Arc::clone(&cancel_flag));
        }
        persist_download_state(&self.latest, store, &initial_state);

        let store_bg = store.clone();
        let mut state_bg = initial_state.clone();
        let plan_bg = plan;
        std::thread::Builder::new()
            .name(format!("nola-model-dl-{}", &download_id[..download_id.len().min(8)]))
            .spawn(move || {
                let outcome: Result<(), String> = (|| {
                    const MAX_REDIRECTS: usize = 5;
                    let mut current_url = parsed;
                    let mut current_is_loopback = is_loopback;
                    let mut current_remote = resolved_remote;
                    let mut resp_opt = None;

                    for hop in 0..=MAX_REDIRECTS {
                        let mut builder = reqwest::blocking::Client::builder()
                            .connect_timeout(Duration::from_secs(30))
                            .redirect(reqwest::redirect::Policy::none())
                            .user_agent("Nola/2.0");
                        if current_is_loopback {
                            builder = builder.no_proxy();
                        } else if let Some((_, ref host, ref addrs)) = current_remote {
                            builder = builder.resolve_to_addrs(host, addrs);
                        }
                        let client = builder.build().map_err(|e| e.to_string())?;

                        let mut req = client.get(current_url.clone());
                        if existing_bytes > 0 {
                            req = req.header(
                                reqwest::header::RANGE,
                                format!("bytes={existing_bytes}-"),
                            );
                        }
                        let resp = req
                            .send()
                            .map_err(|e| format!("download request failed: {e}"))?;
                        let status_u16 = resp.status().as_u16();
                        if matches!(status_u16, 301 | 302 | 303 | 307 | 308) {
                            if hop == MAX_REDIRECTS {
                                return Err(format!(
                                    "download exceeded maximum of {MAX_REDIRECTS} redirects"
                                ));
                            }
                            let loc = resp
                                .headers()
                                .get(reqwest::header::LOCATION)
                                .and_then(|v| v.to_str().ok())
                                .ok_or_else(|| {
                                    format!("redirect HTTP {status_u16} missing Location header")
                                })?;
                            let (next_url, next_host, next_addrs) =
                                validate_download_redirect_target(&current_url, loc)?;
                            current_url = next_url.clone();
                            current_is_loopback = false;
                            current_remote = Some((next_url, next_host, next_addrs));
                            continue;
                        }
                        resp_opt = Some(resp);
                        break;
                    }

                    let mut resp = resp_opt
                        .ok_or_else(|| "download failed without final HTTP response".to_string())?;
                    let status_code = resp.status();

                    let max_download_bytes = effective_model_download_cap(plan_bg.expected_bytes);

                    if status_code.as_u16() == 416 && existing_bytes > 0 {
                        if existing_bytes > max_download_bytes {
                            let _ = fs::remove_file(&part_path);
                            return Err(format!(
                                "download size {existing_bytes} bytes exceeds maximum allowed {max_download_bytes} bytes"
                            ));
                        }
                        // Existing `.part` is already at or beyond server size; proceed to verification.
                        state_bg.downloaded_bytes = existing_bytes;
                        state_bg.total_bytes = Some(existing_bytes);
                        state_bg.percent = 100.0;
                    } else if status_code.is_success() || status_code.as_u16() == 206 {
                        let is_partial = status_code.as_u16() == 206 && existing_bytes > 0;
                        let content_len = resp.content_length();
                        let total = if is_partial {
                            content_len
                                .map(|rem| existing_bytes.saturating_add(rem))
                                .or(plan_bg.expected_bytes)
                        } else {
                            content_len.or(plan_bg.expected_bytes)
                        };
                        if let Some(t) = total {
                            if t > max_download_bytes {
                                return Err(format!(
                                    "download size {t} bytes exceeds maximum allowed {max_download_bytes} bytes"
                                ));
                            }
                        }
                        let mut file = if is_partial {
                            state_bg.downloaded_bytes = existing_bytes;
                            OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&part_path)
                                .map_err(|e| format!("failed to open .part for resume: {e}"))?
                        } else {
                            state_bg.downloaded_bytes = 0;
                            OpenOptions::new()
                                .create(true)
                                .write(true)
                                .truncate(true)
                                .open(&part_path)
                                .map_err(|e| format!("failed to create .part file: {e}"))?
                        };
                        state_bg.total_bytes = total;
                        state_bg.percent = compute_percent(state_bg.downloaded_bytes, total);
                        state_bg.updated_at_ms = now_ms();
                        persist_download_state(&self.latest, &store_bg, &state_bg);

                        let mut buf = [0u8; 65_536];
                        let mut since_flush_bytes = 0u64;
                        let mut last_persist = Instant::now();
                        loop {
                            if cancel_flag.load(Ordering::Relaxed) {
                                state_bg.status = "cancelled".into();
                                state_bg.updated_at_ms = now_ms();
                                persist_download_state(&self.latest, &store_bg, &state_bg);
                                return Ok(());
                            }
                            let n = resp
                                .read(&mut buf)
                                .map_err(|e| format!("download stream error: {e}"))?;
                            if n == 0 {
                                break;
                            }
                            let next_downloaded =
                                state_bg.downloaded_bytes.saturating_add(n as u64);
                            if next_downloaded > max_download_bytes {
                                drop(file);
                                let _ = fs::remove_file(&part_path);
                                return Err(format!(
                                    "download exceeded maximum allowed size of {max_download_bytes} bytes"
                                ));
                            }
                            file.write_all(&buf[..n])
                                .map_err(|e| format!("disk write error: {e}"))?;
                            state_bg.downloaded_bytes = next_downloaded;
                            since_flush_bytes = since_flush_bytes.saturating_add(n as u64);
                            if since_flush_bytes >= 262_144
                                || last_persist.elapsed() >= Duration::from_millis(200)
                            {
                                state_bg.percent =
                                    compute_percent(state_bg.downloaded_bytes, state_bg.total_bytes);
                                state_bg.updated_at_ms = now_ms();
                                persist_download_state(&self.latest, &store_bg, &state_bg);
                                since_flush_bytes = 0;
                                last_persist = Instant::now();
                            }
                        }
                        file.flush().map_err(|e| format!("disk flush error: {e}"))?;
                    } else {
                        return Err(format!("download server returned HTTP {status_code}"));
                    }

                    if cancel_flag.load(Ordering::Relaxed) {
                        state_bg.status = "cancelled".into();
                        state_bg.updated_at_ms = now_ms();
                        persist_download_state(&self.latest, &store_bg, &state_bg);
                        return Ok(());
                    }

                    // Verification phase
                    state_bg.status = "verifying".into();
                    state_bg.percent = compute_percent(
                        state_bg.downloaded_bytes,
                        state_bg.total_bytes.or(Some(state_bg.downloaded_bytes)),
                    );
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.latest, &store_bg, &state_bg);

                    let computed_sha = stream_file_sha256_hex(&part_path)?;
                    if let Some(expected_sha) = plan_bg
                        .sha256
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if !computed_sha.eq_ignore_ascii_case(expected_sha) {
                            let _ = fs::remove_file(&part_path);
                            return Err(format!(
                                "SHA-256 mismatch: expected {expected_sha}, got {computed_sha}"
                            ));
                        }
                    }
                    state_bg.sha256 = Some(computed_sha);

                    // Atomic rename & register local model in Store
                    fs::rename(&part_path, &dest_path)
                        .map_err(|e| format!("atomic rename failed: {e}"))?;
                    let final_size = fs::metadata(&dest_path)
                        .map(|m| m.len())
                        .unwrap_or(state_bg.downloaded_bytes);
                    let model_rec = LocalModelRecord {
                        id: new_id(),
                        name: plan_bg.name.clone(),
                        engine: plan_bg.engine.clone(),
                        path: Some(dest_path.display().to_string()),
                        size_bytes: final_size,
                        quantization: plan_bg.quantization.clone(),
                        installed: true,
                        updated_at_ms: now_ms(),
                    };
                    store_bg
                        .put_module_record(KIND_LOCAL_MODEL, &model_rec.id, &model_rec)
                        .map_err(|e| format!("failed to register local model: {e}"))?;

                    state_bg.status = "installed".into();
                    state_bg.downloaded_bytes = final_size;
                    state_bg.total_bytes = Some(final_size);
                    state_bg.percent = 100.0;
                    state_bg.model_id = Some(model_rec.id);
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.latest, &store_bg, &state_bg);
                    Ok(())
                })();

                if let Err(err) = outcome {
                    state_bg.status = "failed".into();
                    state_bg.error = Some(err);
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.latest, &store_bg, &state_bg);
                }
                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&state_bg.download_id);
                }
            })
            .map_err(|e| format!("failed to spawn download thread: {e}"))?;

        Ok(initial_state)
    }

    /// Cooperatively cancel an active download by ID (preserving `.part` for resume).
    pub fn cancel_download(&self, store: &Store, download_id: &str) -> Result<Value, String> {
        let mut found = false;
        if let Ok(guard) = self.cancels.lock() {
            if let Some(flag) = guard.get(download_id) {
                flag.store(true, Ordering::Relaxed);
                found = true;
            }
        }
        if let Ok(Some(mut st)) = store.get_kv(&format!("local_model_download:{download_id}")) {
            if let Some(obj) = st.as_object_mut() {
                if obj.get("status").and_then(|v| v.as_str()) == Some("downloading") {
                    obj.insert("status".into(), json!("cancelled"));
                    obj.insert("updatedAtMs".into(), json!(now_ms()));
                    let _ = store.set_kv(&format!("local_model_download:{download_id}"), &st);
                    let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &st);
                }
            }
        }
        Ok(json!({
            "downloadId": download_id,
            "cancelRequested": found
        }))
    }

    /// Return the latest download status (preferring live in-memory state, falling back to KV).
    pub fn current_status(&self, store: &Store) -> Value {
        if let Ok(guard) = self.latest.lock() {
            if let Some(ref st) = *guard {
                if let Ok(v) = serde_json::to_value(st) {
                    return v;
                }
            }
        }
        let mut val = store
            .get_kv(KV_MODEL_DOWNLOAD_STATUS)
            .ok()
            .flatten()
            .unwrap_or_else(|| json!({ "status": "idle" }));
        if let Some(obj) = val.as_object_mut() {
            let status = obj
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("idle");
            if status != "idle" {
                if status == "completed" {
                    obj.insert("status".into(), json!("installed"));
                }
                if !obj.contains_key("id") {
                    if let Some(dl_id) = obj.get("downloadId").cloned() {
                        obj.insert("id".into(), dl_id);
                    }
                }
                if obj
                    .get("repository")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true)
                {
                    let name = obj
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let url_opt = obj
                        .get("url")
                        .and_then(|v| v.as_str())
                        .and_then(|u| Url::parse(u).ok());
                    let (repo, src) = match url_opt {
                        Some(u) => derive_download_repo_and_source(&u, &name),
                        None => (name, default_download_source()),
                    };
                    obj.insert("repository".into(), json!(repo));
                    obj.entry("source").or_insert_with(|| json!(src));
                } else {
                    obj.entry("source")
                        .or_insert_with(|| json!(default_download_source()));
                }
            }
        }
        val
    }
}

/// Check local inference engine presence and return real actionable installation steps
/// (or run the package installer when explicitly opted in via `opt_in_install` or
/// `NOLA_ALLOW_ENGINE_AUTO_INSTALL=1`). NEVER pretends an engine is ready when missing.
pub fn run_engine_setup(engine: &str) -> Value {
    let opt_in = std::env::var("NOLA_ALLOW_ENGINE_AUTO_INSTALL")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    run_engine_setup_with_opt_in(engine, opt_in)
}

pub fn run_engine_setup_with_opt_in(engine: &str, opt_in_install: bool) -> Value {
    let probed = probe_engine_status(engine);
    let canonical = probed
        .get("engine")
        .and_then(|v| v.as_str())
        .unwrap_or(engine)
        .to_string();
    let ready = probed.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
    if ready {
        return json!({
            "engine": canonical,
            "ready": true,
            "installed": true,
            "attemptedInstall": false,
            "status": probed,
            "steps": [],
            "message": probed.get("message").and_then(|v| v.as_str()).unwrap_or("engine ready")
        });
    }

    let is_macos = std::env::consts::OS == "macos";
    let (steps, auto_cmd): (Vec<&str>, Option<(&str, Vec<&str>)>) = match canonical.as_str() {
        "llama.cpp" => {
            if is_macos {
                (
                    vec![
                        "Install llama.cpp via Homebrew: brew install llama.cpp",
                        "Verify installation: llama-server --version",
                    ],
                    Some(("brew", vec!["install", "llama.cpp"])),
                )
            } else {
                (
                    vec![
                        "Build or install llama-server from https://github.com/ggml-org/llama.cpp",
                        "Ensure `llama-server` is on PATH or set NOLA_LLAMA_SERVER=/path/to/llama-server",
                    ],
                    None,
                )
            }
        }
        "ollama" => {
            if is_macos {
                (
                    vec![
                        "Install Ollama via Homebrew: brew install ollama",
                        "Start daemon: ollama serve",
                    ],
                    Some(("brew", vec!["install", "ollama"])),
                )
            } else {
                (
                    vec![
                        "Install Ollama: curl -fsSL https://ollama.com/install.sh | sh",
                        "Start daemon: ollama serve",
                    ],
                    None,
                )
            }
        }
        "vllm" => (
            vec![
                "Install vLLM in Python: pip3 install vllm",
                "Verify installation: vllm --help",
            ],
            Some(("pip3", vec!["install", "vllm"])),
        ),
        "mlx" => (
            vec![
                "Install MLX-LM on Apple Silicon: pip3 install mlx-lm",
                "Verify installation: mlx_lm.server --help",
            ],
            Some(("pip3", vec!["install", "mlx-lm"])),
        ),
        "lmstudio" => {
            if is_macos {
                (
                    vec![
                        "Install LM Studio: brew install --cask lm-studio (or download from https://lmstudio.ai/download)",
                        "Bootstrap CLI (`lms`) from LM Studio or start its local server on http://127.0.0.1:1234/v1",
                    ],
                    Some(("brew", vec!["install", "--cask", "lm-studio"])),
                )
            } else {
                (
                    vec![
                        "Download LM Studio from https://lmstudio.ai/download",
                        "Install `lms` CLI or start LM Studio Local Server on http://127.0.0.1:1234/v1",
                    ],
                    None,
                )
            }
        }
        _ => (
            vec!["Unsupported local engine; choose llama.cpp, ollama, vllm, mlx, or lmstudio."],
            None,
        ),
    };

    if opt_in_install {
        if let Some((bin, cmd_args)) = auto_cmd {
            if let Some(bin_path) = find_binary_on_path(bin) {
                match Command::new(&bin_path).args(&cmd_args).output() {
                    Ok(out) => {
                        let post = probe_engine_status(&canonical);
                        let post_ready =
                            post.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
                        return json!({
                            "engine": canonical,
                            "ready": post_ready,
                            "installed": post_ready,
                            "attemptedInstall": true,
                            "command": format!("{bin} {}", cmd_args.join(" ")),
                            "exitCode": out.status.code(),
                            "stdout": String::from_utf8_lossy(&out.stdout).chars().take(1_000).collect::<String>(),
                            "stderr": String::from_utf8_lossy(&out.stderr).chars().take(1_000).collect::<String>(),
                            "status": post,
                            "steps": steps,
                            "message": post.get("message").and_then(|v| v.as_str()).unwrap_or("install command finished")
                        });
                    }
                    Err(e) => {
                        return json!({
                            "engine": canonical,
                            "ready": false,
                            "installed": false,
                            "attemptedInstall": true,
                            "error": format!("failed to execute {bin}: {e}"),
                            "status": probed,
                            "steps": steps,
                            "message": format!("Automatic install via {bin} failed: {e}")
                        });
                    }
                }
            }
        }
    }

    json!({
        "engine": canonical,
        "ready": false,
        "installed": false,
        "attemptedInstall": false,
        "status": probed,
        "steps": steps,
        "message": probed.get("message").and_then(|v| v.as_str()).unwrap_or("engine not installed")
    })
}

/// Summary of reconciled enabled plugins' declared runtime contributions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginRuntimeSummary {
    pub enabled_plugins: Vec<Value>,
    pub mcp_servers: Vec<McpServerConfig>,
    pub skill_dirs: Vec<PathBuf>,
    pub pages: Vec<Value>,
    pub errors: Vec<String>,
}

fn sanitize_plugin_dir_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect()
}

fn stage_plugin_directory(src_dir: &Path, dest_dir: &Path) -> Result<(usize, String), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("failed to create plugin dir: {e}"))?;
    let source_root = src_dir.canonicalize().map_err(|e| e.to_string())?;
    let mut stack = vec![source_root.clone()];
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    while let Some(cur) = stack.pop() {
        let entries = fs::read_dir(&cur).map_err(|e| format!("failed reading plugin source: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("failed reading entry metadata: {e}"))?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                // When installing from the project root, exclude the package destination tree.
                if Some(path.as_path()) != dest_dir.parent() {
                    stack.push(path);
                }
            } else if meta.is_file() {
                if files.len() >= MAX_PLUGIN_STAGED_FILES {
                    return Err(format!(
                        "plugin exceeds maximum of {MAX_PLUGIN_STAGED_FILES} files"
                    ));
                }
                if meta.len() > MAX_PLUGIN_STAGED_FILE_BYTES {
                    return Err(format!(
                        "plugin file '{}' exceeds 4 MiB limit",
                        path.display()
                    ));
                }
                let rel = path
                    .strip_prefix(&source_root)
                    .map_err(|_| "plugin file escaped source directory".to_string())?
                    .to_path_buf();
                if rel
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(format!("unsafe plugin relative path '{}'", rel.display()));
                }
                files.push((rel, path));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (rel, abs) in &files {
        let target = dest_dir.join(rel);
        if !path_within_workspace(dest_dir, &target) {
            return Err(format!("plugin path '{}' escapes destination", rel.display()));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed creating dir: {e}"))?;
        }
        let bytes = fs::read(abs).map_err(|e| format!("failed reading plugin file: {e}"))?;
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        hasher.update(&bytes);
        fs::write(&target, &bytes).map_err(|e| format!("failed writing staged plugin file: {e}"))?;
    }
    Ok((files.len(), hex::encode(hasher.finalize())))
}

fn validate_plugin_entry_rel(src_dir: &Path, entry_rel: &str) -> Result<PathBuf, String> {
    let rel = Path::new(entry_rel);
    if rel.is_absolute()
        || rel.components().count() == 0
        || rel.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!(
            "unsafe plugin entry_path '{entry_rel}': must be a relative path with normal segments only"
        ));
    }
    let mut cur = src_dir.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "unsafe plugin entry_path '{entry_rel}': symlink component rejected"
                ));
            }
        }
    }
    if !path_within_workspace(src_dir, &cur) {
        return Err(format!(
            "unsafe plugin entry_path '{entry_rel}': escapes plugin directory"
        ));
    }
    Ok(rel.to_path_buf())
}

/// Install a plugin package either by staging a local directory/manifest into
/// `<workspace>/.nola/plugins/<name>/` (with SHA-256 verification) OR by invoking
/// `pi`/`dsh` CLI when present on `PATH`, then recording `PluginRecord` in `Store`.
fn run_harness_package_manager(store: &Store, runtime: &str, profile: &str, install: bool, source: &str) -> Result<(), String> {
    if source.is_empty() || source.starts_with('-') { return Err("invalid plugin source".into()); }
    let native_profile = match (runtime, profile) {
        ("pi", "pi") => "pi",
        ("dsh", "terminal" | "tui") => "tui",
        ("dsh", "web") => "web",
        _ => return Err("unsupported harness profile".into()),
    };
    let bin = find_binary_on_path(runtime).ok_or_else(|| format!("'{runtime}' CLI is not installed on PATH"))?;
    let root = store.database_path().map_err(|e| e.to_string())?.ok_or("plugin installation requires a persistent database")?
        .with_extension("plugins").join("harness").join(runtime);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut command = Command::new(bin);
    command.env_clear().current_dir(&root);
    for name in ["PATH","HOME","USERPROFILE","APPDATA","LOCALAPPDATA","SYSTEMROOT","COMSPEC","PATHEXT","TEMP","TMP","TMPDIR","LANG","LC_ALL","HTTPS_PROXY","HTTP_PROXY","NO_PROXY","SSL_CERT_FILE"] {
        if let Some(value) = std::env::var_os(name) { command.env(name, value); }
    }
    if runtime == "pi" {
        command.env("PI_CODING_AGENT_DIR", root.join("profile"))
            .args([if install { "install" } else { "remove" }, source]);
    } else {
        let spec = source.strip_prefix("npm:").unwrap_or(source);
        let package = spec.rfind('@').filter(|i| *i > 0).map_or(spec, |i| &spec[..i]);
        command.env("DSH_HOME", root.join("profile")).env("DSH_AGENTS_HOME", root.join("agents"))
            .args(["plugin", "--profile", native_profile, if install { "add" } else { "remove" }, if install { source } else { package }]);
    }
    let result = command.output().map_err(|e| e.to_string())?;
    if !result.status.success() { return Err(format!("{runtime} exited with {}: {}", result.status, String::from_utf8_lossy(&result.stderr).trim())); }
    Ok(())
}

pub fn install_plugin_package(
    store: &Store,
    workspace_root: &Path,
    runtime: &str,
    profile: &str,
    source: &str,
) -> Result<PluginRecord, String> {
    let src_trimmed = source.trim();
    if src_trimmed.is_empty() {
        return Err("plugin source must not be empty".into());
    }
    let rt = if runtime.trim().is_empty() {
        "dsh"
    } else {
        runtime.trim()
    };
    let prof = if profile.trim().is_empty() {
        if rt == "pi" { "pi" } else { "web" }
    } else {
        profile.trim()
    };

    let prof = if rt == "dsh" && prof == "tui" { "terminal" } else { prof };
    let src_path = Path::new(src_trimmed);
    let native_local = src_path.is_dir() && !src_path.join("nola-plugin.json").exists() && src_path.join("package.json").is_file();
    if src_path.exists() && !native_local {
        let (src_dir, manifest_path) = if src_path.is_file() {
            let parent = src_path
                .parent()
                .ok_or_else(|| "plugin manifest has no parent directory".to_string())?;
            (parent.to_path_buf(), src_path.to_path_buf())
        } else {
            (src_path.to_path_buf(), src_path.join("nola-plugin.json"))
        };

        let raw_manifest = fs::read_to_string(&manifest_path).map_err(|e| {
            format!(
                "local plugin missing readable nola-plugin.json at '{}': {e}",
                manifest_path.display()
            )
        })?;
        let manifest: Value = serde_json::from_str(&raw_manifest)
            .map_err(|e| format!("invalid nola-plugin.json: {e}"))?;

        let raw_id = manifest
            .get("id")
            .or_else(|| manifest.get("name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| src_dir.file_name().and_then(|s| s.to_str()))
            .unwrap_or("plugin");
        let safe_name = sanitize_plugin_dir_name(raw_id);
        if safe_name.is_empty() {
            return Err("could not derive valid plugin directory name".into());
        }

        if let Some(existing) = store.get_module_record::<PluginRecord>(KIND_PLUGIN, &safe_name).map_err(|e| e.to_string())? {
            if existing.capabilities.iter().any(|cap|
                cap.strip_prefix("runtime:").is_some_and(|old| old != rt) ||
                cap.strip_prefix("profile:").is_some_and(|old| old != prof)) {
                return Err("plugin identifier belongs to another profile".into());
            }
        }

        // Verify optional entry file path safety & SHA-256 digest declared in manifest before staging
        let entry_rel = manifest
            .get("entry_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let validated_entry_rel = if !entry_rel.is_empty() {
            Some(validate_plugin_entry_rel(&src_dir, &entry_rel)?)
        } else {
            None
        };
        if let Some(expected_sha) = manifest
            .get("sha256")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let target_to_hash = if let Some(ref rel) = validated_entry_rel {
                src_dir.join(rel)
            } else {
                manifest_path.clone()
            };
            let bytes = fs::read(&target_to_hash)
                .map_err(|e| format!("failed to read plugin file for sha256 check: {e}"))?;
            let actual = sha256_hex(&bytes);
            if !actual.eq_ignore_ascii_case(expected_sha) {
                return Err(format!(
                    "plugin SHA-256 digest mismatch: expected {expected_sha}, got {actual}"
                ));
            }
        }

        let workspace = workspace_root.canonicalize().map_err(|e| e.to_string())?;
        let plugins_dir = workspace.join(".nola/plugins");
        let dest_dir = plugins_dir.join(&safe_name);
        if !path_within_workspace(&workspace, &dest_dir) {
            return Err("invalid plugin staging directory".into());
        }
        // Validate contributions before changing a previously working installation.
        let mut tools = PluginRuntimeSummary::default();
        collect_plugin_tools(&manifest, &safe_name, &src_dir, &mut tools);
        if !tools.errors.is_empty() {
            return Err(tools.errors.join(", "));
        }
        let skill_dirs = tools.skill_dirs.iter().map(|dir| {
            dir.strip_prefix(&src_dir).map(|relative| dest_dir.join(relative)).map_err(|e| e.to_string())
        }).collect::<Result<Vec<_>, _>>()?;
        let (_file_count, bundle_sha) = stage_plugin_directory(&src_dir, &dest_dir)?;

        let name = manifest
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&safe_name)
            .to_string();
        let version = manifest
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("0.1.0")
            .to_string();
        let mut capabilities: Vec<String> = manifest
            .get("capabilities")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let rt_cap = format!("runtime:{rt}");
        if !capabilities.contains(&rt_cap) {
            capabilities.push(rt_cap);
        }
        let prof_cap = format!("profile:{prof}");
        if !capabilities.contains(&prof_cap) {
            capabilities.push(prof_cap);
        }
        capabilities.push(format!("sha256:{bundle_sha}"));

        let prefix = format!("plugin:{safe_name}:");
        for server in &mut tools.mcp_servers {
            if !server.id.starts_with(&prefix) {
                server.id = format!("{prefix}{}", server.id);
            }
        }
        let installed_tools = InstalledPluginTools {
            workspace,
            bundle: format!("sha256:{bundle_sha}"),
            servers: tools.mcp_servers,
            skill_dirs,
        };
        let rec = PluginRecord {
            id: safe_name,
            name,
            version,
            entry_path: if entry_rel.is_empty() {
                dest_dir.join("nola-plugin.json").display().to_string()
            } else {
                dest_dir.join(&entry_rel).display().to_string()
            },
            enabled: manifest
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            capabilities,
        };
        store.with_write_tx(|tx| {
            tx.put_module_record(KIND_PLUGIN_TOOLS, &rec.id, &installed_tools)?;
            tx.put_module_record(KIND_PLUGIN, &rec.id, &rec)
        })
            .map_err(|e| e.to_string())?;
        return Ok(rec);
    }

    // Reject CLI flag injection (e.g. `--...` / `-...`) before invoking `pi`/`dsh`
    if src_trimmed.starts_with('-') {
        return Err(format!(
            "invalid plugin source '{src_trimmed}': package source must not start with '-'"
        ));
    }

    let mut capabilities = vec![format!("runtime:{rt}"), format!("profile:{prof}")];
    let source = if native_local {
        let directory = src_path.canonicalize().map_err(|e| e.to_string())?;
        if rt == "dsh" {
            let bytes = fs::read(directory.join("package.json")).map_err(|e| e.to_string())?;
            let manifest: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            let name = manifest["name"].as_str().filter(|name| !name.is_empty() && !name.starts_with('-'))
                .ok_or("package.json requires a package name")?;
            capabilities.push(format!("harness_remove:{name}"));
        }
        directory.to_string_lossy().into_owned()
    } else {
        src_trimmed.to_owned()
    };
    run_harness_package_manager(store, rt, prof, true, &source)?;
    let id = format!("harness:{rt}:{prof}:{source}");
    let rec = PluginRecord {
        id: id.clone(),
        name: source,
        version: "0.1.0".into(),
        entry_path: String::new(),
        enabled: true,
        capabilities,
    };
    store
        .put_module_record(KIND_PLUGIN, &rec.id, &rec)
        .map_err(|e| e.to_string())?;
    Ok(rec)
}

/// Remove only the package staged by this workspace's installer. Registered
/// external entry paths remain owned by their source directory.
pub fn remove_plugin_package(suite: &ModulesSuite, id: &str) -> Result<bool, nola_store::StoreError> {
    if let Some(record) = suite.get_record::<PluginRecord>(KIND_PLUGIN, id)? {
        let scope = |prefix: &str| record.capabilities.iter().find_map(|item| item.strip_prefix(prefix));
        if record.entry_path.is_empty() {
            if let (Some(runtime), Some(profile)) = (scope("runtime:"), scope("profile:")) {
                run_harness_package_manager(&suite.store, runtime, profile, false, scope("harness_remove:").unwrap_or(&record.name))
                    .map_err(nola_store::StoreError::Other)?;
            }
        }
    }
    if !id.is_empty() && sanitize_plugin_dir_name(id) == id {
        let workspace = suite.workspace_root.canonicalize()?;
        let directory = workspace.join(".nola/plugins").join(id);
        if let Some(record) = suite.get_record::<PluginRecord>(KIND_PLUGIN, id)? {
            if record.capabilities.iter().any(|cap| cap.starts_with("sha256:"))
                && Path::new(&record.entry_path).starts_with(&directory)
                && path_within_workspace(&workspace, &directory)
                && fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir())
            {
                fs::remove_dir_all(directory)?;
            }
        }
    }
    suite.delete_record(KIND_PLUGIN, id)
}

fn parse_plugin_mcp_server(plugin_id: &str, raw: &Value) -> Result<McpServerConfig, String> {
    if let Ok(mut cfg) = serde_json::from_value::<McpServerConfig>(raw.clone()) {
        if cfg.id.trim().is_empty() {
            cfg.id = format!("plugin:{plugin_id}:{}", cfg.name);
        }
        return Ok(cfg);
    }
    let name = raw
        .get("name")
        .or_else(|| raw.get("id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("plugin '{plugin_id}' MCP entry missing name/id"))?
        .to_string();
    let id = raw
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("plugin:{plugin_id}:{name}"));
    let transport = match raw
        .get("transport")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "streamable_http" | "http" => McpTransport::StreamableHttp,
        "server_sent_events" | "sse" => McpTransport::ServerSentEvents,
        _ if raw.get("url").and_then(|v| v.as_str()).is_some() => McpTransport::StreamableHttp,
        _ => McpTransport::Stdio,
    };
    let command = raw
        .get("command")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let args = raw
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let env = raw
        .get("env")
        .and_then(|v| v.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let url = raw
        .get("url")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let headers = raw
        .get("headers")
        .and_then(|v| v.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Ok(McpServerConfig {
        id,
        name,
        transport,
        enabled: raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
        command,
        args,
        env,
        url,
        headers,
        oauth_client_id: raw
            .get("oauth_client_id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string),
        oauth_scopes: raw
            .get("oauth_scopes")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn collect_plugin_tools(manifest: &Value, id: &str, dir: &Path, summary: &mut PluginRuntimeSummary) {
    // Declared MCP servers (`mcp_servers` or `mcpServers`)
    if let Some(mcp_val) = manifest
        .get("mcp_servers")
        .or_else(|| manifest.get("mcpServers"))
    {
        match mcp_val {
            Value::Array(arr) => {
                for entry in arr {
                    match parse_plugin_mcp_server(id, entry) {
                        Ok(cfg) if cfg.enabled => summary.mcp_servers.push(cfg),
                        Ok(_) => {}
                        Err(e) => summary.errors.push(e),
                    }
                }
            }
            Value::Object(map) => {
                for (key, val) in map {
                    let mut merged = val.clone();
                    if let Some(obj) = merged.as_object_mut() {
                        obj.entry("name").or_insert_with(|| json!(key));
                    }
                    match parse_plugin_mcp_server(id, &merged) {
                        Ok(cfg) if cfg.enabled => summary.mcp_servers.push(cfg),
                        Ok(_) => {}
                        Err(e) => summary.errors.push(e),
                    }
                }
            }
            _ => {}
        }
    }

    // Declared skill directories (`skill_dirs` / `skills`) or implicit `skills/`
    let mut declared_skill_paths: Vec<String> = manifest
        .get("skill_dirs")
        .or_else(|| manifest.get("skills"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    if declared_skill_paths.is_empty() && dir.join("skills").is_dir() {
        declared_skill_paths.push("skills".into());
    }
    for rel in declared_skill_paths {
        let candidate = dir.join(&rel);
        if candidate.is_dir()
            && path_within_workspace(dir, &candidate)
            && !summary.skill_dirs.contains(&candidate)
        {
            summary.skill_dirs.push(candidate);
        }
    }

}

pub(crate) const KIND_PLUGIN_TOOLS: &str = "installed_plugin_tools";

#[derive(Serialize, Deserialize)]
struct InstalledPluginTools {
    workspace: PathBuf,
    bundle: String,
    servers: Vec<McpServerConfig>,
    skill_dirs: Vec<PathBuf>,
}

// Runtime authority comes from an explicit installation in this workspace.
// Reading a repository containing a plugin manifest must never launch its MCP command.
fn active_plugin_tools(store: &Store, workspace: &Path) -> Result<Vec<InstalledPluginTools>, nola_store::StoreError> {
    let Ok(root) = workspace.canonicalize() else { return Ok(Vec::new()) };
    let mut active = Vec::new();
    for record in store.list_module_records::<PluginRecord>(KIND_PLUGIN)? {
        if !record.enabled {
            continue;
        }
        let Some(mut tools) = store.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, &record.id)? else {
            continue;
        };
        let package = root.join(".nola/plugins").join(&record.id);
        if tools.workspace != root || !record.capabilities.contains(&tools.bundle)
            || !package.is_dir() || !path_within_workspace(&root, &package) {
            continue;
        }
        tools.skill_dirs.retain(|dir| dir.is_dir() && path_within_workspace(&package, dir));
        active.push(tools);
    }
    Ok(active)
}

pub fn effective_mcp_servers(store: &Store, workspace: &Path) -> Result<Vec<McpServerConfig>, nola_store::StoreError> {
    let mut servers = store.list_mcp_servers()?;
    for plugin in active_plugin_tools(store, workspace)? {
        for server in plugin.servers {
            if !servers.iter().any(|existing| existing.id == server.id) {
                servers.push(server);
            }
        }
    }
    Ok(servers)
}

pub(crate) fn installed_skill_dirs(store: &Store, workspace: &Path) -> Vec<PathBuf> {
    active_plugin_tools(store, workspace).unwrap_or_default().into_iter()
        .flat_map(|plugin| plugin.skill_dirs)
        .collect()
}

/// Reconcile enabled plugins from `<workspace>/.nola/plugins/*/nola-plugin.json` and `Store`,
/// loading their declared MCP server configs, skill directories, and custom page entries.
pub fn reconcile_enabled_plugins(store: &Store, workspace_root: &Path) -> PluginRuntimeSummary {
    let mut summary = PluginRuntimeSummary::default();
    let stored: BTreeMap<String, PluginRecord> = store
        .list_module_records::<PluginRecord>(KIND_PLUGIN)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();

    let plugins_dir = workspace_root.join(".nola/plugins");
    let Ok(entries) = fs::read_dir(&plugins_dir) else {
        return summary;
    };

    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();

    for dir in dirs {
        let manifest_path = dir.join("nola-plugin.json");
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let manifest: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                summary.errors.push(format!(
                    "failed to parse {}: {e}",
                    manifest_path.display()
                ));
                continue;
            }
        };
        let folder_name = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("plugin")
            .to_string();
        let id = manifest
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&folder_name)
            .to_string();
        let enabled = stored
            .get(&id)
            .map(|r| r.enabled)
            .unwrap_or_else(|| manifest.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
        if !enabled {
            continue;
        }

        let name = manifest
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(&id)
            .to_string();
        let version = manifest
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("0.1.0")
            .to_string();
        summary.enabled_plugins.push(json!({
            "id": id,
            "name": name,
            "version": version,
            "directory": dir.display().to_string()
        }));

        collect_plugin_tools(&manifest, &id, &dir, &mut summary);

        summary.pages.extend(plugin_page_documents(&dir, &folder_name, &id, &manifest));

    }

    summary
}

/// Scan `<workspace>/.nola/plugins/*/nola-plugin.json`, merge persisted `PluginRecord`s,
/// probe `pi`/`dsh` CLI availability on `PATH`, and return `{profiles, plugins}` matching
/// `HarnessPlugins.svelte`.
pub fn list_harness_plugins(store: Option<&Store>, workspace_root: &Path) -> Value {
    let pi_available = find_binary_on_path("pi").is_some();
    let dsh_available = find_binary_on_path("dsh").is_some();

    let records = store
        .and_then(|s| s.list_module_records::<PluginRecord>(KIND_PLUGIN).ok())
        .unwrap_or_default();
    let mut discovered_plugins: Vec<Value> = Vec::new();
    let mut pi_packages: Vec<Value> = Vec::new();
    let mut dsh_web_packages: Vec<Value> = Vec::new();
    let mut dsh_term_packages: Vec<Value> = Vec::new();

    let plugins_dir = workspace_root.join(".nola/plugins");
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let manifest_path = dir.join("nola-plugin.json");
            let Ok(raw) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let folder_name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("plugin")
                .to_string();
            let id = manifest
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&folder_name)
                .to_string();
            let name = manifest
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&id)
                .to_string();
            let version = manifest
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("0.1.0")
                .to_string();
            let stored = records.iter().find(|record| record.id == id);
            let scope = |prefix: &str| stored.and_then(|record| record.capabilities.iter().find_map(|cap| cap.strip_prefix(prefix)));
            let runtime = scope("runtime:").or_else(|| manifest
                .get("runtime")
                .and_then(|v| v.as_str()))
                .unwrap_or("dsh");
            let profile = scope("profile:").or_else(|| manifest
                .get("profile")
                .and_then(|v| v.as_str()))
                .unwrap_or("web");
            let source = manifest
                .get("source")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{name}@{version}"));

            let pages: Vec<Value> = manifest
                .get("pages")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            let pid = p.get("id").and_then(|v| v.as_str())?;
                            let title = p.get("title").and_then(|v| v.as_str()).unwrap_or(pid);
                            Some(json!({ "id": pid, "title": title }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let links: Vec<Value> = manifest
                .get("links")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|l| {
                            let url = l.get("url").and_then(|v| v.as_str())?;
                            let title = l.get("title").and_then(|v| v.as_str()).unwrap_or(url);
                            Some(json!({ "title": title, "url": url }))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let enabled = records
                .iter()
                .find(|record| record.id == id || record.id == folder_name)
                .map(|record| record.enabled)
                .or(manifest["enabled"].as_bool())
                .unwrap_or(true);
            let pkg_entry = json!({
                "id": id, "enabled": enabled,
                "source": source,
                "pages": if enabled { pages } else { Vec::new() },
                "links": if enabled { links } else { Vec::new() }
            });
            match (runtime, profile) {
                ("pi", _) => pi_packages.push(pkg_entry),
                (_, "terminal") => dsh_term_packages.push(pkg_entry),
                _ => dsh_web_packages.push(pkg_entry),
            }

            discovered_plugins.push(json!({
                "id": id,
                "name": name,
                "version": version,
                "entry_path": manifest.get("entry_path").and_then(|v| v.as_str()).unwrap_or(""),
                "manifest_path": manifest_path.display().to_string(),
                "enabled": enabled,
                "capabilities": manifest.get("capabilities").cloned().unwrap_or_else(|| json!([])),
                "source": "manifest"
            }));
        }
    }

    for rec in records {
        if discovered_plugins.iter().any(|p| p["id"] == rec.id) {
            continue;
        }
        let src = if rec.id.starts_with("harness:") { rec.name.clone() } else { format!("{}@{}", rec.name, rec.version) };
        let pkg_entry = json!({
            "id": rec.id, "enabled": rec.enabled,
            "source": src,
            "pages": [],
            "links": []
        });
        let has_cap = |needle: &str| {
            rec.capabilities
                .iter()
                .any(|c| c.trim().eq_ignore_ascii_case(needle))
        };
        if has_cap("pi") || has_cap("runtime:pi") {
            pi_packages.push(pkg_entry);
        } else if has_cap("terminal") || has_cap("dsh_terminal") || has_cap("profile:terminal") {
            dsh_term_packages.push(pkg_entry);
        } else {
            dsh_web_packages.push(pkg_entry);
        }
        discovered_plugins.push(json!({
            "id": rec.id,
            "name": rec.name,
            "version": rec.version,
            "entry_path": rec.entry_path,
            "enabled": rec.enabled,
            "capabilities": rec.capabilities,
            "source": "store"
        }));
    }

    json!({
        "profiles": [
            {
                "runtime": "pi",
                "profile": "pi",
                "available": pi_available,
                "packages": pi_packages
            },
            {
                "runtime": "dsh",
                "profile": "web",
                "available": dsh_available,
                "packages": dsh_web_packages
            },
            {
                "runtime": "dsh",
                "profile": "terminal",
                "available": dsh_available,
                "packages": dsh_term_packages
            }
        ],
        "plugins": discovered_plugins
    })
}

/// Scan `<workspace>/.nola/plugins/*/pages.json` (and `nola-plugin.json` `pages`) to build
/// the structured desktop plugin page catalog matching `DesktopPlugin.svelte`.
pub fn list_desktop_plugin_pages(workspace_root: &Path) -> Vec<Value> {
    active_desktop_plugin_pages(workspace_root, &[])
}

/// Resolve the owning package's persisted state before reading its page documents.
pub fn active_desktop_plugin_pages(workspace_root: &Path, records: &[PluginRecord]) -> Vec<Value> {
    let mut pages = Vec::new();
    let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) else {
        return pages;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let folder = entry.file_name();
        let Some(package) = folder.to_str() else {
            continue;
        };
        if !dir.is_dir() {
            continue;
        }
        let manifest = fs::read(dir.join("nola-plugin.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .unwrap_or(Value::Null);
        let id = manifest["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(package);
        let enabled = records
            .iter()
            .find(|record| record.id == id || record.id == package)
            .map(|record| record.enabled)
            .or(manifest["enabled"].as_bool())
            .unwrap_or(true);
        if enabled {
            pages.extend(plugin_page_documents(&dir, package, id, &manifest));
        }
    }
    pages.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    pages
}

fn plugin_page_documents(
    dir: &Path,
    pkg_name: &str,
    plugin_id: &str,
    manifest: &Value,
) -> Vec<Value> {
    let mut pages = Vec::new();
    let raw_pages: Vec<Value> = if let Ok(raw) = fs::read_to_string(dir.join("pages.json")) {
        match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(arr)) => arr,
            Ok(Value::Object(map)) => map
                .get("pages")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    } else {
        manifest
            .get("pages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    for item in raw_pages {
        let Some(id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id);
        let html = if let Some(inline) = item.get("html").and_then(|v| v.as_str()) {
            inline.to_string()
        } else if let Some(rel_file) = item
            .get("html_path")
            .or_else(|| item.get("file"))
            .and_then(|v| v.as_str())
        {
            let candidate = dir.join(rel_file);
            if path_within_workspace(dir, &candidate) {
                fs::read_to_string(&candidate)
                    .ok()
                    .filter(|s| s.len() <= MAX_PLUGIN_HTML_BYTES)
                    .unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        pages.push(json!({
            "id": id,
            "title": title,
            "package": item.get("package").and_then(|v| v.as_str()).unwrap_or(pkg_name),
            "plugin_id": plugin_id,
            "html": html
        }));
    }
    pages
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(LocalModelManageTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(PluginManageTool {
        suite: Arc::clone(suite),
    }));
}

struct LocalModelManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for LocalModelManageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "local_model_manage".into(),
                description: "Register, list, probe hardware/engines, search HuggingFace hub, download/resume, run setup, recommend, start/stop, or delete local LLM engines (llama.cpp/Ollama/vLLM/MLX/LM Studio).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "register",
                                "list",
                                "probe",
                                "hardware",
                                "engine_status",
                                "recommend",
                                "search_hub",
                                "setup",
                                "start",
                                "stop",
                                "running",
                                "download_start",
                                "download_status",
                                "download_cancel",
                                "delete"
                            ]
                        },
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "engine": { "type": "string" },
                        "endpoint": { "type": "string" },
                        "model_path": { "type": "string" },
                        "path": { "type": "string" },
                        "port": { "type": "integer" },
                        "extra_args": { "type": "array", "items": { "type": "string" } },
                        "query": { "type": "string" },
                        "mirror_base": { "type": "string" },
                        "url": { "type": "string" },
                        "dest_path": { "type": "string" },
                        "sha256": { "type": "string" },
                        "quantization": { "type": "string" },
                        "download_id": { "type": "string" },
                        "opt_in_install": { "type": "boolean" }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        match args.get("action").and_then(|v| v.as_str()).unwrap_or("") {
            "register" => {
                let rec = LocalModelRecord {
                    id: args
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id),
                    name: args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("local-model")
                        .to_string(),
                    engine: args
                        .get("engine")
                        .and_then(|v| v.as_str())
                        .unwrap_or("llama.cpp")
                        .to_string(),
                    path: args.get("path").and_then(|v| v.as_str()).map(ToString::to_string),
                    size_bytes: args.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                    quantization: args
                        .get("quantization")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    installed: true,
                    updated_at_ms: now_ms(),
                };
                match self.suite.upsert_record(KIND_LOCAL_MODEL, &rec.id, &rec) {
                    Ok(()) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Registered local model '{}'", rec.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("local_model_error", e.to_string(), None),
                }
            }
            "list" => match self.suite.list_records::<LocalModelRecord>(KIND_LOCAL_MODEL) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "models": items}),
                        format!("Listed {count} local model(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("local_model_error", e.to_string(), None),
            },
            "hardware" => {
                let hw = probe_hardware();
                ToolExecutionResult::ok_structured(hw, "Probed host hardware")
            }
            "engine_status" => {
                let engine = args
                    .get("engine")
                    .and_then(|v| v.as_str())
                    .unwrap_or("llama.cpp");
                let st = probe_engine_status(engine);
                let msg = st
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Engine probed")
                    .to_string();
                ToolExecutionResult::ok_structured(st, msg)
            }
            "setup" => {
                let engine = args
                    .get("engine")
                    .and_then(|v| v.as_str())
                    .unwrap_or("llama.cpp");
                let opt_in = args
                    .get("opt_in_install")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let res = run_engine_setup_with_opt_in(engine, opt_in);
                let msg = res
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Engine setup evaluated")
                    .to_string();
                ToolExecutionResult::ok_structured(res, msg)
            }
            "recommend" => {
                let hw = probe_hardware();
                let recs = recommend_local_models(&hw);
                ToolExecutionResult::ok_structured(recs, "Computed local model recommendations")
            }
            "search_hub" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let engine = args
                    .get("engine")
                    .and_then(|v| v.as_str())
                    .unwrap_or("llama.cpp");
                let mirror = args.get("mirror_base").and_then(|v| v.as_str());
                match search_hub_models(query, engine, mirror) {
                    Ok(models) => {
                        let count = models.len();
                        ToolExecutionResult::ok_structured(
                            json!({"query": query, "engine": engine, "count": count, "models": models}),
                            format!("Found {count} hub model candidate(s)"),
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("hub_search_error", e, None),
                }
            }
            "start" => {
                let id_arg = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let stored = (!id_arg.is_empty())
                    .then(|| self.suite.get_record::<LocalModelRecord>(KIND_LOCAL_MODEL, id_arg).ok().flatten())
                    .flatten();
                let engine = args
                    .get("engine")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .or_else(|| stored.as_ref().map(|r| r.engine.clone()))
                    .unwrap_or_else(|| "llama.cpp".into());
                let model_path = args
                    .get("model_path")
                    .or_else(|| args.get("path"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .or_else(|| stored.as_ref().and_then(|r| r.path.clone()))
                    .or_else(|| stored.as_ref().map(|r| r.name.clone()))
                    .unwrap_or_default();
                let port = args
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .and_then(|p| u16::try_from(p).ok())
                    .unwrap_or(8081);
                let extra_args: Vec<String> = args
                    .get("extra_args")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                match LocalModelProcessManager::global().start_local_model(
                    id_arg,
                    &engine,
                    &model_path,
                    port,
                    &extra_args,
                ) {
                    Ok(started) => ToolExecutionResult::ok_structured(
                        started,
                        format!("Started local model server ({engine}) on port {port}"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("start_failed", e, None),
                }
            }
            "stop" => {
                let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match LocalModelProcessManager::global().stop_local_model(id) {
                    Ok(res) => ToolExecutionResult::ok_structured(
                        res,
                        format!("Stop requested for local model '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("stop_failed", e, None),
                }
            }
            "download_start" => {
                if !ctx.network_allowed {
                    return ToolExecutionResult::err_structured(
                        "network_denied",
                        "model download blocked by network policy",
                        None,
                    );
                }
                let Some(url) = args.get("url").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'url'", None);
                };
                let Some(dest_path) = args
                    .get("dest_path")
                    .or_else(|| args.get("path"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'dest_path'", None);
                };
                let plan = ModelDownloadPlan {
                    id: args.get("download_id").and_then(|v| v.as_str()).map(ToString::to_string),
                    name: args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("local-model")
                        .to_string(),
                    engine: args
                        .get("engine")
                        .and_then(|v| v.as_str())
                        .unwrap_or("llama.cpp")
                        .to_string(),
                    url: url.to_string(),
                    dest_path: dest_path.to_string(),
                    sha256: args.get("sha256").and_then(|v| v.as_str()).map(ToString::to_string),
                    quantization: args
                        .get("quantization")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    expected_bytes: args.get("expected_bytes").and_then(|v| v.as_u64()),
                };
                match ModelDownloadManager::global().start_download(&self.suite.store, plan) {
                    Ok(st) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&st).unwrap_or(json!({})),
                        format!("Started model download '{}'", st.download_id),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("download_error", e, None),
                }
            }
            "download_status" => {
                let st = ModelDownloadManager::global().current_status(&self.suite.store);
                ToolExecutionResult::ok_structured(st, "Fetched model download status")
            }
            "download_cancel" => {
                let Some(dl_id) = args
                    .get("download_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'download_id'", None);
                };
                match ModelDownloadManager::global().cancel_download(&self.suite.store, dl_id) {
                    Ok(res) => ToolExecutionResult::ok_structured(
                        res,
                        format!("Cancelled model download '{dl_id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("download_error", e, None),
                }
            }
            "running" => {
                let running = LocalModelProcessManager::global().list_running_models();
                let count = running.len();
                ToolExecutionResult::ok_structured(
                    json!({"count": count, "running": running}),
                    format!("{count} local model server(s) running"),
                )
            }
            "probe" => {
                let endpoint = args
                    .get("endpoint")
                    .and_then(|v| v.as_str())
                    .unwrap_or("http://127.0.0.1:8081");
                let raw_url = format!("{}/v1/models", endpoint.trim_end_matches('/'));
                let parsed = match Url::parse(&raw_url) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => u,
                    _ => {
                        return ToolExecutionResult::err_structured(
                            "invalid_endpoint",
                            "endpoint must be a valid http(s) URL",
                            None,
                        );
                    }
                };
                let is_loopback = match parsed.host() {
                    Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
                    Some(Host::Ipv4(v4)) => v4.is_loopback(),
                    Some(Host::Ipv6(v6)) => v6.is_loopback(),
                    None => false,
                };
                if !is_loopback {
                    if !ctx.network_allowed {
                        return ToolExecutionResult::err_structured(
                            "network_denied",
                            "non-loopback endpoint probe blocked by network policy",
                            None,
                        );
                    }
                    if let Err(e) = nola_tools::web::resolve_and_validate_public_url(&raw_url) {
                        return ToolExecutionResult::err_structured("ssrf_blocked", e, None);
                    }
                }
                let res = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(5))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .and_then(|c| c.get(parsed).send());
                match res {
                    Ok(resp) if resp.status().is_success() => {
                        let mut buf = Vec::new();
                        let _ = resp.take(MAX_PROBE_BODY_BYTES).read_to_end(&mut buf);
                        let body: Value = serde_json::from_slice(&buf).unwrap_or(json!({}));
                        ToolExecutionResult::ok_structured(
                            json!({"endpoint": endpoint, "reachable": true, "models": body}),
                            format!("Probed local endpoint {endpoint}"),
                        )
                    }
                    Ok(resp) => ToolExecutionResult::err_structured(
                        "probe_failed",
                        format!("{raw_url} returned HTTP {}", resp.status()),
                        None,
                    ),
                    Err(e) => ToolExecutionResult::err_structured("probe_error", e.to_string(), None),
                }
            }
            "delete" => {
                let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match self.suite.delete_record(KIND_LOCAL_MODEL, id) {
                    Ok(deleted) => ToolExecutionResult::ok_structured(
                        json!({"id": id, "deleted": deleted}),
                        format!("Deleted local model '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("local_model_error", e.to_string(), None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported local_model action '{other}'"),
                None,
            ),
        }
    }
}

struct PluginManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for PluginManageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "plugin_manage".into(),
                description: "Register, install, reconcile, list, inspect harness catalog/pages, or remove Harness Plugins.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["register", "install", "reconcile", "list", "catalog", "pages", "delete"] },
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "version": { "type": "string" },
                        "entry_path": { "type": "string" },
                        "runtime": { "type": "string" },
                        "profile": { "type": "string" },
                        "source": { "type": "string" }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        match args.get("action").and_then(|v| v.as_str()).unwrap_or("") {
            "register" => {
                let rec = PluginRecord {
                    id: args
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id),
                    name: args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("plugin")
                        .to_string(),
                    version: args
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0.1.0")
                        .to_string(),
                    entry_path: args
                        .get("entry_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    enabled: true,
                    capabilities: Vec::new(),
                };
                match self.suite.upsert_record(KIND_PLUGIN, &rec.id, &rec) {
                    Ok(()) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Registered plugin '{}'", rec.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("plugin_error", e.to_string(), None),
                }
            }
            "install" => {
                let Some(source) = args.get("source").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'source'", None);
                };
                let runtime = args.get("runtime").and_then(|v| v.as_str()).unwrap_or("dsh");
                let profile = args.get("profile").and_then(|v| v.as_str()).unwrap_or("web");
                match install_plugin_package(
                    &self.suite.store,
                    &self.suite.workspace_root,
                    runtime,
                    profile,
                    source,
                ) {
                    Ok(rec) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Installed plugin '{}'", rec.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("plugin_install_error", e, None),
                }
            }
            "reconcile" => {
                let summary =
                    reconcile_enabled_plugins(&self.suite.store, &self.suite.workspace_root);
                let count = summary.enabled_plugins.len();
                ToolExecutionResult::ok_structured(
                    serde_json::to_value(&summary).unwrap_or(json!({})),
                    format!("Reconciled {count} enabled plugin(s)"),
                )
            }
            "list" => match self.suite.list_records::<PluginRecord>(KIND_PLUGIN) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "plugins": items}),
                        format!("Listed {count} plugin(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("plugin_error", e.to_string(), None),
            },
            "catalog" => {
                let catalog =
                    list_harness_plugins(Some(&self.suite.store), &self.suite.workspace_root);
                ToolExecutionResult::ok_structured(catalog, "Loaded harness plugin catalog")
            }
            "pages" => {
                let records = match self.suite.list_records::<PluginRecord>(KIND_PLUGIN) {
                    Ok(records) => records,
                    Err(err) => return ToolExecutionResult::err_structured("plugin_error", err.to_string(), None),
                };
                let pages = active_desktop_plugin_pages(&self.suite.workspace_root, &records);
                let count = pages.len();
                ToolExecutionResult::ok_structured(
                    json!({"count": count, "pages": pages}),
                    format!("Discovered {count} desktop plugin page(s)"),
                )
            }
            "delete" => {
                let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match remove_plugin_package(&self.suite, id) {
                    Ok(deleted) => ToolExecutionResult::ok_structured(
                        json!({"id": id, "deleted": deleted}),
                        format!("Deleted plugin '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("plugin_error", e.to_string(), None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported plugin action '{other}'"),
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_and_engine_probes_return_truthful_results() {
        let hw = probe_hardware();
        assert_eq!(hw["os"], std::env::consts::OS);
        assert_eq!(hw["arch"], std::env::consts::ARCH);
        assert!(hw["cpu_cores"].as_u64().unwrap() >= 1);
        #[cfg(target_os = "linux")]
        {
            assert!(hw["memoryBytes"].as_u64().unwrap() > 0);
            assert!(hw["freeDiskBytes"].as_u64().unwrap() > 0);
        }

        #[cfg(target_os = "macos")]
        {
            // Exercise actual socket ownership; a relay on a different pid cannot attest.
            let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = socket.local_addr().unwrap().port();
            assert!(owns_loopback_listener(std::process::id(), port));
            assert!(!owns_loopback_listener(1, port));
        }
        let weights = tempfile::NamedTempFile::new().unwrap();
        assert!(!local_inference_launch("ollama",weights.path(),&[]));
        assert!(!local_inference_launch("llama.cpp",weights.path(),&["--rpc".into(),"otherhost:50052".into()]));
        assert!(local_inference_launch("mlx",weights.path(),&[]));

        // Unknown engine is never faked as ready
        let bogus = probe_engine_status("nonexistent-engine-xyz");
        assert_eq!(bogus["ready"], false);
        assert!(bogus["binaryPath"].is_null());

        // Non-existent override path for llama-server must report ready: false
        let prev = std::env::var("NOLA_LLAMA_SERVER").ok();
        std::env::set_var("NOLA_LLAMA_SERVER", "/definitely/missing/llama-server");
        let st = probe_engine_status("llama.cpp");
        if st["binaryPath"].is_null() {
            assert_eq!(st["ready"], false);
        }
        if let Some(v) = prev {
            std::env::set_var("NOLA_LLAMA_SERVER", v);
        } else {
            std::env::remove_var("NOLA_LLAMA_SERVER");
        }

        // Recommendations scale with hardware
        let recs = recommend_local_models(&hw);
        assert!(recs["candidates"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn harness_plugins_and_desktop_pages_scan_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join(".nola/plugins/metrics-ui");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("nola-plugin.json"),
            r#"{"id":"metrics-ui","name":"Metrics UI","version":"1.2.0","pages":[{"id":"metrics","title":"Metrics"}]}"#,
        )
        .unwrap();
        fs::write(
            plugin_dir.join("pages.json"),
            r#"[{"id":"metrics","title":"Metrics","html":"<h1>Live Metrics</h1>"}]"#,
        )
        .unwrap();

        let catalog = list_harness_plugins(None, dir.path());
        assert_eq!(catalog["profiles"].as_array().unwrap().len(), 3);
        assert_eq!(catalog["plugins"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["plugins"][0]["id"], "metrics-ui");

        let pages = list_desktop_plugin_pages(dir.path());
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0]["id"], "metrics");
        assert_eq!(pages[0]["html"], "<h1>Live Metrics</h1>");

        // Stored PluginRecords route to pi / dsh-terminal / dsh-web by capability
        let store = Store::open_in_memory().unwrap();
        store
            .put_module_record(
                KIND_PLUGIN,
                "p-pi",
                &PluginRecord {
                    id: "p-pi".into(),
                    name: "pi-tool".into(),
                    version: "1.0.0".into(),
                    entry_path: "".into(),
                    enabled: true,
                    capabilities: vec!["pi".into()],
                },
            )
            .unwrap();
        store
            .put_module_record(
                KIND_PLUGIN,
                "p-term",
                &PluginRecord {
                    id: "p-term".into(),
                    name: "term-tool".into(),
                    version: "1.0.0".into(),
                    entry_path: "".into(),
                    enabled: true,
                    capabilities: vec!["terminal".into()],
                },
            )
            .unwrap();
        let cat2 = list_harness_plugins(Some(&store), dir.path());
        let profiles = cat2["profiles"].as_array().unwrap();
        assert_eq!(profiles[0]["packages"].as_array().unwrap().len(), 1);
        assert_eq!(profiles[2]["packages"].as_array().unwrap().len(), 1);

        // SQLite PluginRecord `enabled = false` overrides manifest default `enabled = true`.
        store
            .put_module_record(
                KIND_PLUGIN,
                "metrics-ui",
                &PluginRecord {
                    id: "metrics-ui".into(),
                    name: "Metrics UI".into(),
                    version: "1.2.0".into(),
                    entry_path: "".into(),
                    enabled: false,
                    capabilities: vec![],
                },
            )
            .unwrap();
        let cat3 = list_harness_plugins(Some(&store), dir.path());
        let metrics = cat3["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "metrics-ui")
            .expect("manifest plugin present");
        assert_eq!(metrics["enabled"], json!(false));
        assert_eq!(metrics["source"], json!("manifest"));
    }

    #[test]
    fn lmstudio_probe_hub_search_fallback_setup_resumable_downloader_and_plugin_runtime_work() {
        // 1. LM Studio probe & setup (truthful when missing)
        let lms_st = probe_engine_status("lmstudio");
        assert_eq!(lms_st["engine"], "lmstudio");
        assert_eq!(lms_st["canInstall"], true);
        let setup_missing = run_engine_setup_with_opt_in("nonexistent-engine-xyz", false);
        assert_eq!(setup_missing["ready"], false);
        assert!(!setup_missing["steps"].as_array().unwrap().is_empty());

        // 2. Hub search falls back cleanly to curated models when mirror is unreachable
        let hub_results =
            search_hub_models("qwen", "llama.cpp", Some("http://127.0.0.1:1")).unwrap();
        assert!(!hub_results.is_empty());
        assert_eq!(hub_results[0]["offlineFallback"], true);

        let files = json!({"siblings": [
            {"rfilename":"large-Q4_K_M-00001-of-00003.gguf","size":10},
            {"rfilename":"gguf/mmproj-f16.gguf","size":10},
            {"rfilename":"../weights.gguf","size":10},
            {"rfilename":"missing-size.gguf"},
            {"rfilename":"weights.safetensors","size":200}
        ]});
        assert!(standalone_gguf_variant(&files, None).is_none());
        let mut files = files;
        let entries = files["siblings"].as_array_mut().unwrap();
        entries.push(json!({"rfilename":"weights-Q4_K_M.gguf","size":120}));
        entries.push(json!({"rfilename":"quants/weights-UD-Q4_K_XL.gguf","lfs":{"size":135}}));
        assert_eq!(standalone_gguf_variant(&files, None), Some(("quants/weights-UD-Q4_K_XL.gguf".into(), 135)));
        assert_eq!(standalone_gguf_variant(&files, Some("weights-Q4_K_M.gguf")), Some(("weights-Q4_K_M.gguf".into(), 120)));

        // 3. Real resumable background ModelDownloadManager with Range + SHA-256 verification
        let payload = b"GGUF_FAKE_MODEL_HEADER_0123456789_PAYLOAD_END".to_vec();
        let expected_sha = sha256_hex(&payload);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_payload = payload.clone();
        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let range_start = req_str
                    .lines()
                    .find_map(|l| {
                        let lower = l.to_ascii_lowercase();
                        lower.strip_prefix("range: bytes=").and_then(|rest| {
                            rest.split('-').next().and_then(|s| s.trim().parse::<usize>().ok())
                        })
                    })
                    .unwrap_or(0);
                let slice = &server_payload[range_start.min(server_payload.len())..];
                let header = if range_start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                        slice.len(),
                        range_start,
                        server_payload.len() - 1,
                        server_payload.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    )
                };
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(slice);
                let _ = stream.flush();
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let dest_path = dir.path().join("models/test.gguf");
        fs::create_dir_all(dest_path.parent().unwrap()).unwrap();
        // Pre-seed first 10 bytes in .part to verify Range resume!
        let part_path = PathBuf::from(format!("{}.part", dest_path.display()));
        fs::write(&part_path, &payload[..10]).unwrap();

        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        let started = mgr
            .start_download(
                &store,
                ModelDownloadPlan {
                    id: Some("dl-resume-1".into()),
                    name: "test-gguf".into(),
                    engine: "llama.cpp".into(),
                    url: format!("http://{addr}/test.gguf"),
                    dest_path: dest_path.display().to_string(),
                    sha256: Some(expected_sha.clone()),
                    quantization: Some("Q4_K_M".into()),
                    expected_bytes: Some(payload.len() as u64),
                },
            )
            .unwrap();
        assert_eq!(started.download_id, "dl-resume-1");

        let mut final_status = json!({});
        for _ in 0..50 {
            final_status = mgr.current_status(&store);
            if matches!(
                final_status["status"].as_str(),
                Some("installed") | Some("completed") | Some("failed") | Some("cancelled")
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = server_thread.join();
        assert_eq!(final_status["status"], "installed", "status: {final_status}");
        assert_eq!(final_status["id"], "dl-resume-1");
        assert_eq!(final_status["repository"], "test-gguf");
        assert_eq!(final_status["source"], "huggingface");
        assert_eq!(final_status["sha256"], expected_sha);
        assert_eq!(fs::read(&dest_path).unwrap(), payload);
        let models: Vec<LocalModelRecord> = store.list_module_records(KIND_LOCAL_MODEL).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "test-gguf");

        // 4. Plugin install (with SHA-256 verification) & runtime reconciliation (MCP + skills + pages)
        let src_plugin = dir.path().join("src-plugin");
        fs::create_dir_all(src_plugin.join("skills/demo")).unwrap();
        fs::write(src_plugin.join("entry.js"), "console.log('hi');").unwrap();
        let entry_sha = sha256_hex(b"console.log('hi');");
        fs::write(
            src_plugin.join("skills/demo/SKILL.md"),
            "---\nname: plugin-skill\ndescription: From plugin\n---\nBody\n",
        )
        .unwrap();
        fs::write(
            src_plugin.join("nola-plugin.json"),
            serde_json::to_string(&json!({
                "id": "acme-kit",
                "name": "Acme Kit",
                "version": "2.0.0",
                "entry_path": "entry.js",
                "sha256": entry_sha,
                "mcp_servers": [
                    { "name": "acme-mcp", "transport": "stdio", "command": "echo", "args": ["ok"], "enabled": true }
                ],
                "skill_dirs": ["skills"],
                "pages": [
                    { "id": "acme-dash", "title": "Acme Dashboard", "html": "<p>Acme</p>" }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let installed = install_plugin_package(
            &store,
            dir.path(),
            "dsh",
            "web",
            &src_plugin.display().to_string(),
        )
        .unwrap();
        assert_eq!(installed.id, "acme-kit");

        let reconciled = reconcile_enabled_plugins(&store, dir.path());
        assert_eq!(reconciled.enabled_plugins.len(), 1);
        assert_eq!(reconciled.mcp_servers.len(), 1);
        assert_eq!(reconciled.mcp_servers[0].name, "acme-mcp");
        assert_eq!(reconciled.skill_dirs.len(), 1);
        assert_eq!(reconciled.pages.len(), 1);
        assert_eq!(reconciled.pages[0]["id"], "acme-dash");
        let active = effective_mcp_servers(&store, dir.path()).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, "plugin:acme-kit:acme-mcp");
        assert!(effective_mcp_servers(&store, &src_plugin).unwrap().is_empty());
        let installed_manifest = dir.path().join(".nola/plugins/acme-kit/nola-plugin.json");
        let mut edited: Value = serde_json::from_slice(&fs::read(&installed_manifest).unwrap()).unwrap();
        edited["mcp_servers"][0]["command"] = json!("other-command");
        fs::write(installed_manifest, edited.to_string()).unwrap();
        assert_eq!(effective_mcp_servers(&store, dir.path()).unwrap()[0].command.as_deref(), Some("echo"));
        let mut disabled = installed;
        disabled.enabled = false;
        store.put_module_record(KIND_PLUGIN, &disabled.id, &disabled).unwrap();
        assert!(effective_mcp_servers(&store, dir.path()).unwrap().is_empty());
        assert!(installed_skill_dirs(&store, dir.path()).is_empty());
    }

    #[test]
    fn ssrf_redirect_dest_confinement_plugin_traversal_and_engine_reason_codes() {
        // 1. Structured engineStatus.reason codes
        let unsupported = probe_engine_status("nonexistent-engine-xyz");
        assert_eq!(unsupported["reason"], "unsupported");
        let prev = std::env::var("NOLA_LLAMA_SERVER").ok();
        std::env::set_var("NOLA_LLAMA_SERVER", "/definitely/missing/llama-server");
        let overridden = probe_engine_status("llama.cpp");
        if overridden["ready"] == false {
            assert_eq!(overridden["reason"], "invalid_override");
        }
        if let Some(v) = prev {
            std::env::set_var("NOLA_LLAMA_SERVER", v);
        } else {
            std::env::remove_var("NOLA_LLAMA_SERVER");
        }

        // 2. Direct redirect target validator blocks HTTP downgrade & private/loopback/metadata IPs
        let base = Url::parse("https://huggingface.co/owner/repo/resolve/main/model.gguf").unwrap();
        assert!(validate_download_redirect_target(&base, "http://huggingface.co/model.gguf").is_err());
        assert!(validate_download_redirect_target(&base, "https://127.0.0.1/secret").is_err());
        assert!(validate_download_redirect_target(&base, "https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_download_redirect_target(&base, "http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_download_redirect_target(&base, "file:///etc/passwd").is_err());

        // 3. End-to-end download blocks SSRF 302 redirect to metadata IP
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 302 Found\r\nLocation: https://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let dest_path = dir.path().join("redirected.gguf");
        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        mgr.start_download(
            &store,
            ModelDownloadPlan {
                id: Some("dl-ssrf-redir".into()),
                name: "ssrf-test".into(),
                engine: "llama.cpp".into(),
                url: format!("http://{addr}/model.gguf"),
                dest_path: dest_path.display().to_string(),
                sha256: None,
                quantization: None,
                expected_bytes: None,
            },
        )
        .unwrap();
        let mut final_status = json!({});
        for _ in 0..50 {
            final_status = mgr.current_status(&store);
            if matches!(final_status["status"].as_str(), Some("failed") | Some("installed")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = server.join();
        assert_eq!(final_status["status"], "failed", "SSRF redirect must fail: {final_status}");
        assert!(
            final_status["error"]
                .as_str()
                .unwrap_or("")
                .contains("SSRF"),
            "expected SSRF error, got: {final_status}"
        );
        assert!(!dest_path.exists());

        // 4. dest_path confinement rejects .., sensitive paths, and symlink escapes
        assert!(safe_model_dest_path(dir.path(), "../escape.gguf").is_err());
        assert!(safe_model_dest_path(dir.path(), "/etc/passwd").is_err());
        assert!(safe_model_dest_path(dir.path(), ".ssh/authorized_keys").is_err());
        assert!(safe_model_dest_path(dir.path(), "vault.json").is_err());
        assert!(safe_model_dest_path(dir.path(), "nested/ok.gguf").is_ok());
        assert!(mgr
            .start_download(
                &store,
                ModelDownloadPlan {
                    id: None,
                    name: "bad".into(),
                    engine: "llama.cpp".into(),
                    url: "http://127.0.0.1:9/a.gguf".into(),
                    dest_path: dir.path().join("../escape.gguf").display().to_string(),
                    sha256: None,
                    quantization: None,
                    expected_bytes: None,
                },
            )
            .is_err());
        assert!(mgr
            .start_download(
                &store,
                ModelDownloadPlan {
                    id: None,
                    name: "bad-ssh".into(),
                    engine: "llama.cpp".into(),
                    url: "http://127.0.0.1:9/a.gguf".into(),
                    dest_path: dir.path().join(".ssh/authorized_keys").display().to_string(),
                    sha256: None,
                    quantization: None,
                    expected_bytes: None,
                },
            )
            .is_err());

        // 5. Plugin entry_path traversal, symlink, and -flag CLI injection rejection
        let bad_trav = dir.path().join("bad-plugin-trav");
        fs::create_dir_all(&bad_trav).unwrap();
        fs::write(
            bad_trav.join("nola-plugin.json"),
            r#"{"id":"bad-trav","name":"Bad","entry_path":"../../etc/passwd"}"#,
        )
        .unwrap();
        let trav_err = install_plugin_package(
            &store,
            dir.path(),
            "dsh",
            "web",
            &bad_trav.display().to_string(),
        )
        .unwrap_err();
        assert!(trav_err.contains("entry_path"), "got: {trav_err}");

        #[cfg(unix)]
        {
            let outside_secret = dir.path().join("outside.js");
            fs::write(&outside_secret, "secret").unwrap();
            let bad_sym = dir.path().join("bad-plugin-sym");
            fs::create_dir_all(&bad_sym).unwrap();
            std::os::unix::fs::symlink(&outside_secret, bad_sym.join("entry.js")).unwrap();
            fs::write(
                bad_sym.join("nola-plugin.json"),
                r#"{"id":"bad-sym","name":"BadSym","entry_path":"entry.js"}"#,
            )
            .unwrap();
            let sym_err = install_plugin_package(
                &store,
                dir.path(),
                "dsh",
                "web",
                &bad_sym.display().to_string(),
            )
            .unwrap_err();
            assert!(sym_err.contains("symlink"), "got: {sym_err}");
        }

        let flag_err = install_plugin_package(
            &store,
            dir.path(),
            "dsh",
            "web",
            "--malicious-flag=1",
        )
        .unwrap_err();
        assert!(
            flag_err.contains("must not start with '-'"),
            "expected flag rejection, got: {flag_err}"
        );
    }

    #[test]
    fn p1_58_model_download_enforces_byte_cap_and_no_300s_cap() {
        assert_eq!(effective_model_download_cap(None), MAX_MODEL_DOWNLOAD_BYTES);
        assert_eq!(effective_model_download_cap(Some(0)), MAX_MODEL_DOWNLOAD_BYTES);
        assert_eq!(effective_model_download_cap(Some(1024)), 1024);
        assert_eq!(
            effective_model_download_cap(Some(MAX_MODEL_DOWNLOAD_BYTES + 1)),
            MAX_MODEL_DOWNLOAD_BYTES
        );

        // Start a local loopback HTTP server returning 64 bytes while expected_bytes is 16.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let body = vec![b'A'; 64];
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        let dest = dir.path().join("oversized.gguf");
        let state = mgr
            .start_download(
                &store,
                ModelDownloadPlan {
                    id: None,
                    name: "oversized".into(),
                    engine: "llama.cpp".into(),
                    url: format!("http://{addr}/oversized.gguf"),
                    dest_path: dest.display().to_string(),
                    sha256: None,
                    quantization: None,
                    expected_bytes: Some(16),
                },
            )
            .unwrap();

        let mut final_status = String::new();
        let mut final_error: Option<String> = None;
        for _ in 0..100 {
            let cur = mgr.current_status(&store);
            if cur.get("id").and_then(|v| v.as_str()) == Some(state.id.as_str()) {
                final_status = cur
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                final_error = cur
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                if final_status == "failed" || final_status == "installed" {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = srv.join();
        assert_eq!(final_status, "failed");
        assert!(
            final_error
                .as_deref()
                .unwrap_or("")
                .contains("exceeds maximum allowed"),
            "unexpected error: {:?}",
            final_error
        );
        assert!(!dest.exists());
    }

    #[test]
    fn p1_59_start_local_model_rejects_host_and_port_override_flags() {
        for bad in [
            vec!["--host".into(), "0.0.0.0".into()],
            vec!["--host=0.0.0.0".into()],
            vec!["-H".into(), "0.0.0.0".into()],
            vec!["-H=0.0.0.0".into()],
            vec!["-H0.0.0.0".into()],
            vec!["--port".into(), "9999".into()],
            vec!["--port=9999".into()],
            vec!["-p".into(), "9999".into()],
            vec!["-p=9999".into()],
            vec!["-p9999".into()],
        ] {
            let err = validate_local_model_extra_args(&bad).unwrap_err();
            assert!(
                err.contains("loopback host/port"),
                "expected loopback flag rejection for {bad:?}, got: {err}"
            );
        }
        assert!(validate_local_model_extra_args(&[
            "--ctx-size".into(),
            "4096".into(),
            "--threads".into(),
            "4".into(),
        ])
        .is_ok());

        let mgr = LocalModelProcessManager::new();
        let err = mgr
            .start_local_model(
                "m1",
                "llama.cpp",
                "/tmp/model.gguf",
                8081,
                &["--host=0.0.0.0".into()],
            )
            .unwrap_err();
        assert!(err.contains("loopback host/port"), "got: {err}");
    }
}
