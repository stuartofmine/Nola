// SPDX-License-Identifier: Apache-2.0
//! Local Models hardware probe, engine runtime process manager, recommendations,
//! and Harness Plugins / Desktop Plugin Pages catalog.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_store::Store;
use nola_tools::{path_within_workspace, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, CapabilityDomain, LocalModelRecord, McpServerConfig,
    PluginRecord, ToolExecutionResult, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::tool_helpers::{
    deferred_spec, delete_record_res, err_tool, list_records_res, ok_json, ok_val,
    unsupported_action, upsert_record_res, Args,
};
use crate::ModulesSuite;

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_any_non_empty(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| env_non_empty(k))
}

fn read_bounded_body(resp: reqwest::blocking::Response, limit: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    resp.take(limit + 1).read_to_end(&mut buf).ok()?;
    (buf.len() <= limit as usize).then_some(buf)
}

const MAX_PROBE_BODY_BYTES: u64 = 256 * 1024;
const MAX_PLUGIN_HTML_BYTES: usize = 512 * 1024;
const MAX_PLUGIN_STAGED_FILES: usize = 64;
const MAX_PLUGIN_STAGED_FILE_BYTES: u64 = 4 * 1024 * 1024;
const KV_MODEL_DOWNLOAD_STATUS: &str = "local_model_download_status";
const KV_MODEL_DOWNLOADS_V2: &str = "local_model_downloads_v2";
const KV_PLUGIN_SIDEBAR_PREFS: &str = "plugin_sidebar_prefs";

/// Unified default context window for local models (256K tokens).
pub const DEFAULT_LOCAL_CONTEXT_TOKENS: u32 = 262_144;
/// Unified minimum configurable context window for local models (64K tokens).
pub const MIN_LOCAL_CONTEXT_TOKENS: u32 = 65_536;

/// Effective default context window clamped to `native` when `native` is smaller and > 0.
pub fn effective_default_local_context(native: Option<u32>) -> u32 {
    match native.filter(|&n| n > 0) {
        Some(n) => DEFAULT_LOCAL_CONTEXT_TOKENS.min(n),
        None => DEFAULT_LOCAL_CONTEXT_TOKENS,
    }
}

/// Effective minimum context window clamped to `native` when `native` is smaller and > 0.
pub fn effective_min_local_context(native: Option<u32>) -> u32 {
    match native.filter(|&n| n > 0) {
        Some(n) => MIN_LOCAL_CONTEXT_TOKENS.min(n),
        None => MIN_LOCAL_CONTEXT_TOKENS,
    }
}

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
    #[cfg(target_os = "windows")]
    {
        if let Ok(val) = std::env::var("PROCESSOR_IDENTIFIER") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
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
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }
        extern "system" {
            fn GlobalMemoryStatusEx(lpBuffer: *mut MemoryStatusEx) -> i32;
        }
        let mut status = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 && status.ull_total_phys > 0 {
            return (Some(status.ull_total_phys), Some(status.ull_avail_phys));
        }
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
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        extern "system" {
            fn GetDiskFreeSpaceExW(
                lpDirectoryName: *const u16,
                lpFreeBytesAvailableToCaller: *mut u64,
                lpTotalNumberOfBytes: *mut u64,
                lpTotalNumberOfFreeBytes: *mut u64,
            ) -> i32;
        }
        let cwd = std::env::current_dir().ok()?;
        let wide: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok != 0 {
            return Some(avail);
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
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        search_dirs.extend(std::env::split_paths(&path_var));
    }
    // GUI-launched desktop apps (e.g. macOS Finder/Dock) inherit a minimal PATH
    // (`/usr/bin:/bin:/usr/sbin:/sbin`), missing Homebrew, nvm, npm, bun, cargo,
    // and user-local CLI directories. Probe standard user bin locations as fallback.
    #[cfg(unix)]
    {
        let resolved_home = std::env::var_os("NOLA_REAL_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| {
                    let s = h.to_string_lossy();
                    if let Some((prefix, _)) = s.split_once("/Library/Application Support/Nola/") {
                        if !prefix.is_empty() {
                            return PathBuf::from(prefix);
                        }
                    }
                    PathBuf::from(h)
                })
            });
        if let Some(home) = resolved_home {
            for rel in [
                ".local/bin",
                ".gemini/antigravity-cli/bin",
                ".claude/local",
                ".opencode/bin",
                ".npm-global/bin",
                ".bun/bin",
                ".cargo/bin",
                ".volta/bin",
                ".asdf/shims",
                ".mise/shims",
                "Library/pnpm",
                ".local/share/pnpm",
                "bin",
            ] {
                search_dirs.push(home.join(rel));
            }
            let nvm_dir = home.join(".nvm/versions/node");
            if let Ok(entries) = std::fs::read_dir(&nvm_dir) {
                let mut versions: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("bin"))
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                search_dirs.extend(versions);
            }
        }
        for sys_dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Applications/Antigravity.app/Contents/Resources/app/bin",
        ] {
            search_dirs.push(PathBuf::from(sys_dir));
        }
    }
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            search_dirs.push(profile.join(".local\\bin"));
            search_dirs.push(profile.join(".cargo\\bin"));
            search_dirs.push(profile.join(".bun\\bin"));
            search_dirs.push(profile.join("AppData\\Roaming\\npm"));
        }
    }
    for dir in search_dirs {
        let direct = dir.join(trimmed);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{trimmed}.{ext}"));
                if is_executable_file(&with_ext) {
                    return Some(with_ext);
                }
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

/// Independent managed runtime root for a local inference engine
/// (`~/.nola/runtimes/llama.cpp` or `~/.nola/runtimes/vllm`), decoupled from app packaging.
pub fn managed_engine_runtime_dir(engine: &str) -> PathBuf {
    let lower = engine.trim().to_ascii_lowercase();
    let norm = match lower.as_str() {
        "llama.cpp" | "llama-server" | "llama" => "llama.cpp",
        "vllm" => "vllm",
        "mlx" | "mlx_lm" | "mlx_lm.server" => "mlx",
        other => other,
    };
    let root = env_non_empty("NOLA_RUNTIMES_DIR")
        .map(PathBuf::from)
        .or_else(|| env_non_empty("NOLA_HOME").map(|h| PathBuf::from(h).join("runtimes")))
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".nola").join("runtimes"))
        })
        .unwrap_or_else(|| PathBuf::from(".nola").join("runtimes"));
    root.join(norm)
}

fn find_managed_engine_binary(canonical_engine: &str) -> Option<PathBuf> {
    let dir = managed_engine_runtime_dir(canonical_engine);
    if !dir.is_dir() {
        return None;
    }
    let bin_name = match canonical_engine {
        "llama.cpp" => {
            if cfg!(windows) {
                "llama-server.exe"
            } else {
                "llama-server"
            }
        }
        "vllm" => {
            let venv_bin = if cfg!(windows) {
                dir.join("venv").join("Scripts").join("vllm.exe")
            } else {
                dir.join("venv").join("bin").join("vllm")
            };
            if is_executable_file(&venv_bin) {
                return Some(venv_bin);
            }
            return None;
        }
        "mlx" => {
            let venv_bin = dir.join("venv").join("bin").join("mlx_lm.server");
            if is_executable_file(&venv_bin) {
                return Some(venv_bin);
            }
            return None;
        }
        _ => return None,
    };
    for candidate in [
        dir.join(bin_name),
        dir.join("bin").join(bin_name),
        dir.join("build").join("bin").join(bin_name),
    ] {
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    // Also check one level down (official llama.cpp archives often extract into `llama-bXXXX/`).
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let sub = entry.path();
            if sub.is_dir() {
                for candidate in [sub.join(bin_name), sub.join("bin").join(bin_name)] {
                    if is_executable_file(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

/// Truthfully probe whether a local inference engine binary is installed and ready.
/// NEVER fakes `ready: true` when the binary is absent.
pub fn probe_engine_status(engine: &str) -> Value {
    let norm = engine.trim().to_ascii_lowercase();
    let backend_env = env_non_empty("NOLA_LLAMA_BACKEND");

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
            } else if std::env::consts::OS == "windows" {
                let gpu = probe_hardware()
                    .get("gpu")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if gpu.contains("nvidia")
                    || gpu.contains("geforce")
                    || gpu.contains("rtx")
                    || gpu.contains("quadro")
                    || gpu.contains("tesla")
                {
                    "cuda"
                } else if gpu.contains("radeon") || gpu.contains("amd") || gpu.contains("intel") {
                    "vulkan"
                } else {
                    "cpu"
                }
            } else {
                "cpu"
            },
        ),
        "ollama" => ("ollama", std::env::var("NOLA_OLLAMA_BIN").ok(), &["ollama"], None, "ollama"),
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
        _ => (engine.trim(), None, &[], None, "unknown"),
    };

    let managed_dir = managed_engine_runtime_dir(canonical_engine);
    let managed_path = find_managed_engine_binary(canonical_engine);
    let binary_path = env_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(find_binary_on_path)
        .or_else(|| managed_path.clone())
        .or_else(|| bin_candidates.iter().find_map(|c| find_binary_on_path(c)));
    let managed_installed = binary_path
        .as_ref()
        .is_some_and(|p| p.starts_with(&managed_dir));
    let runtime_dir = matches!(canonical_engine, "llama.cpp" | "vllm" | "mlx")
        .then(|| managed_dir.display().to_string());
    let llama_variants = if canonical_engine == "llama.cpp" {
        available_llama_cpp_variants()
    } else {
        Vec::new()
    };
    let llama_meta = if canonical_engine == "llama.cpp" {
        read_managed_runtime_meta("llama.cpp")
    } else {
        None
    };

    let mut lmstudio_endpoint: Option<String> = None;
    let mut lmstudio_reachable = false;
    if canonical_engine == "lmstudio" {
        let ep = env_non_empty("NOLA_LMSTUDIO_ENDPOINT")
            .map(|s| s.trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:1234/v1".to_string());
        if let Ok(parsed) = Url::parse(&format!("{ep}/models")) {
            if is_loopback_parsed_url(&parsed) {
                lmstudio_reachable = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_millis(400))
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .and_then(|c| c.get(parsed).send())
                    .is_ok_and(|r| r.status().is_success());
            }
        }
        lmstudio_endpoint = Some(ep);
    }

    let ready = binary_path.is_some() || lmstudio_reachable;
    let backend = if canonical_engine == "llama.cpp" {
        backend_env
            .or_else(|| llama_meta.as_ref().map(|m| m.backend.clone()))
            .unwrap_or_else(|| default_backend.to_string())
    } else {
        default_backend.to_string()
    };
    let has_brew = cfg!(target_os = "macos") && find_binary_on_path("brew").is_some();
    let has_winget = cfg!(target_os = "windows") && find_binary_on_path("winget").is_some();
    let has_uv = find_binary_on_path("uv").is_some();
    let has_python = find_binary_on_path("python3").is_some() || find_binary_on_path("python").is_some();
    let has_pip = find_binary_on_path("pip3").is_some() || find_binary_on_path("pip").is_some();
    let (can_install, not_ready_reason) = match canonical_engine {
        // llama.cpp can be independently downloaded on demand from official ggml-org releases
        // into `~/.nola/runtimes/llama.cpp` across macOS, Windows, and Linux.
        "llama.cpp" => {
            if !llama_variants.is_empty() {
                (true, "installable")
            } else {
                (false, "manual")
            }
        }
        "ollama" => {
            if cfg!(target_os = "macos") {
                if has_brew { (true, "installable") } else { (false, "homebrew_missing") }
            } else if cfg!(target_os = "windows") {
                if has_winget { (true, "installable") } else { (false, "manual") }
            } else {
                (true, "installable")
            }
        }
        // vLLM is installed independently into an isolated venv (`~/.nola/runtimes/vllm/venv`).
        "vllm" => {
            if cfg!(target_os = "windows") {
                (false, "unsupported")
            } else if has_uv || has_python || has_pip {
                (true, "installable")
            } else {
                (false, "manual")
            }
        }
        "mlx" => {
            if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
                if has_uv || has_python || has_pip {
                    (true, "installable")
                } else {
                    (false, "manual")
                }
            } else {
                (false, "unsupported")
            }
        }
        "lmstudio" => (false, "manual"),
        _ => (false, "unsupported"),
    };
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
        not_ready_reason
    };

    let mut status = json!({
        "engine": canonical_engine,
        "ready": ready,
        "binaryPath": binary_path.map(|p| p.display().to_string()),
        "runtimeDir": runtime_dir,
        "managed": managed_installed,
        "endpoint": lmstudio_endpoint,
        "serverReachable": lmstudio_reachable,
        "backend": backend,
        "canInstall": can_install,
        "guideUrl": guide_url,
        "reason": reason,
        "message": message
    });
    if canonical_engine == "llama.cpp" {
        if let Some(obj) = status.as_object_mut() {
            let recommended_variant = llama_variants
                .iter()
                .find(|v| v.recommended)
                .or_else(|| llama_variants.first())
                .map(|v| v.id.clone());
            obj.insert(
                "availableVariants".to_string(),
                serde_json::to_value(&llama_variants).unwrap_or_else(|_| json!([])),
            );
            obj.insert("recommendedVariant".to_string(), json!(recommended_variant));
            obj.insert(
                "installedVariant".to_string(),
                json!(llama_meta.as_ref().map(|m| m.variant.clone())),
            );
            obj.insert("releaseTag".to_string(), json!(llama_cpp_release_tag()));
        }
    }
    status
}

const MAX_LOCAL_MODEL_STDERR_LINES: usize = 40;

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
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
}

impl RunningLocalModel {
    fn kill_and_wait(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn recent_stderr_lines(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn recent_stderr_summary(&self) -> String {
        self.recent_stderr_lines().join("\n")
    }

    fn to_json(&self) -> Value {
        let recent_stderr = self.recent_stderr_lines();
        let mut out = json!({
            "id": self.id,
            "engine": self.engine,
            "model": self.model,
            "port": self.port,
            "endpoint": self.endpoint,
            "pid": self.child.id(),
            "binaryPath": self.binary_path,
            "startedAtMs": self.started_at_ms
        });
        if !recent_stderr.is_empty() {
            if let Some(obj) = out.as_object_mut() {
                obj.insert("recentStderr".into(), json!(recent_stderr));
            }
        }
        out
    }
}

/// Manages local inference server child processes (`llama-server`, `ollama`, `vllm`, `mlx_lm.server`).
pub struct LocalModelProcessManager {
    processes: Mutex<BTreeMap<String, RunningLocalModel>>,
    last_exit_stderr: Mutex<BTreeMap<String, String>>,
}

fn local_inference_launch(engine: &str, weights: &Path, args: &[String]) -> bool {
    if !weights.exists() { return false; }
    match engine {
        "llama.cpp" => {
            if std::env::var_os("LLAMA_ARG_RPC").is_some() { return false; }
            let mut flags = args.iter().peekable();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--flash-attn" | "-fa" => {
                        if let Some(next) = flags.peek() {
                            if matches!(next.as_str(), "on" | "off" | "auto") {
                                let _ = flags.next();
                            }
                        }
                    }
                    "--ctx-size" | "-c" | "--n-gpu-layers" | "-ngl" | "--threads" | "-t" | "--batch-size" | "-b"
                        if flags.next().is_some_and(|v| v.parse::<u64>().is_ok()) => {}
                    _ => return false,
                }
            }
            true
        }
        "vllm" => {
            if std::env::var_os("RAY_ADDRESS").is_some() { return false; }
            let mut flags = args.iter();
            while let Some(flag) = flags.next() {
                match flag.as_str() {
                    "--max-model-len" if flags.next().is_some_and(|v| v.parse::<u64>().is_ok()) => {}
                    _ => return false,
                }
            }
            true
        }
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

const MAX_MODEL_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024 * 1024;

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
            last_exit_stderr: Mutex::new(BTreeMap::new()),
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
        let specs: &[(&[&str], &[&str], bool)] = &[
            (&["--ctx-size", "-c"], &["contextTokens", "context_tokens", "ctxSize"], true),
            (&["--n-gpu-layers", "--gpu-layers", "-ngl"], &["gpuLayers", "gpu_layers"], false),
            (&["--threads", "-t"], &["threads"], true),
            (&["--batch-size", "-b"], &["batchSize", "batch_size"], true),
        ];
        for (flags, keys, positive_only) in specs {
            if has_flag(flags) {
                continue;
            }
            let val = keys.iter().find_map(|k| obj.get(*k)).and_then(|v| {
                if *positive_only {
                    v.as_u64().filter(|&n| n > 0).map(|n| n.to_string())
                } else {
                    v.as_i64().filter(|&n| n >= 0).map(|n| n.to_string())
                }
            });
            if let Some(s) = val {
                out.push(flags[0].to_string());
                out.push(s);
            }
        }
        if !has_flag(&["--flash-attn", "-fa"])
            && Args(params).bool_any(&["flashAttention", "flash_attention"], false)
        {
            out.extend(["--flash-attn".to_string(), "on".to_string()]);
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
        guard.retain(|_, entry| !matches!(entry.child.try_wait(), Ok(Some(_))));
        if let Some(mut old) = guard.remove(&entry_id) {
            old.kill_and_wait();
        }
        if let Some(conflict) = guard.values().find(|e| e.port == effective_port) {
            return Err(format!(
                "port {effective_port} is already held by running local model '{}'",
                conflict.id
            ));
        }

        let port_str = effective_port.to_string();
        let mut cmd = Command::new(&binary_path);
        match canonical_engine {
            "llama.cpp" | "mlx" => {
                cmd.args(["--model", model_trimmed, "--host", "127.0.0.1", "--port", &port_str]);
            }
            "vllm" => {
                cmd.args(["serve", model_trimmed, "--host", "127.0.0.1", "--port", &port_str]);
            }
            "ollama" => {
                cmd.env("OLLAMA_HOST", format!("127.0.0.1:{effective_port}")).arg("serve");
            }
            "lmstudio" => {
                cmd.args(["server", "start", "--port", &port_str]);
            }
            other => {
                return Err(format!("cannot spawn unsupported local engine '{other}'"));
            }
        }
        cmd.args(extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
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

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn '{binary_path}': {e}"))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOCAL_MODEL_STDERR_LINES)));
        if let Some(stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            let _ = std::thread::Builder::new()
                .name(format!(
                    "nola-local-stderr-{}",
                    &entry_id[..entry_id.len().min(8)]
                ))
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let trimmed = line.trim_end();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Ok(mut q) = tail_ref.lock() {
                            if q.len() >= MAX_LOCAL_MODEL_STDERR_LINES {
                                q.pop_front();
                            }
                            q.push_back(trimmed.chars().take(512).collect());
                        }
                    }
                });
        }
        if let Ok(mut exited) = self.last_exit_stderr.lock() {
            exited.remove(&entry_id);
        }
        let entry = RunningLocalModel {
            id: entry_id.clone(),
            engine: canonical_engine.to_string(),
            model: model_trimmed.to_string(),
            port: effective_port,
            endpoint: format!("http://127.0.0.1:{effective_port}"),
            binary_path,
            started_at_ms: now_ms(),
            child,
            local_inference: local_inference_launch(canonical_engine, Path::new(model_trimmed), extra_args),
            stderr_tail,
        };
        let out = entry.to_json();
        guard.insert(entry_id, entry);
        Ok(out)
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.processes.lock() {
            for (_, mut proc_entry) in std::mem::take(&mut *guard) {
                proc_entry.kill_and_wait();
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
                proc_entry.kill_and_wait();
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
            proc_entry.kill_and_wait();
            Ok(json!({
                "id": id,
                "stopped": true,
                "engine": proc_entry.engine,
                "port": proc_entry.port
            }))
        } else {
            Ok(json!({ "id": id, "stopped": false }))
        }
    }

    /// Wait for the same managed process to advertise its usable OpenAI model.
    /// Engines serving several models must identify the configured model by name.
    pub fn wait_for_served_model(&self, id: &str, preferred: &str, timeout: Duration) -> Result<(String, String), String> {
        let format_with_stderr = |base_msg: &str, tail: String| -> String {
            let trimmed = tail.trim();
            if trimmed.is_empty() {
                base_msg.to_owned()
            } else {
                format!("{base_msg}\nstderr:\n{trimmed}")
            }
        };
        let process = || {
            let mut entries = self.processes.lock().map_err(|_| "process manager lock poisoned".to_string())?;
            let Some(entry) = entries.get_mut(id) else {
                let cached = self
                    .last_exit_stderr
                    .lock()
                    .ok()
                    .and_then(|m| m.get(id).cloned())
                    .unwrap_or_default();
                return Err(format_with_stderr("local_model_not_running", cached));
            };
            if let Some(status) = entry.child.try_wait().map_err(|e| e.to_string())? {
                let tail = entry.recent_stderr_summary();
                if !tail.is_empty() {
                    if let Ok(mut exited) = self.last_exit_stderr.lock() {
                        exited.insert(id.to_string(), tail.clone());
                    }
                }
                let code_info = match status.code() {
                    Some(c) => format!("local_model_stopped (exit code {c})"),
                    None => "local_model_stopped (terminated by signal)".to_string(),
                };
                return Err(format_with_stderr(&code_info, tail));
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
                if let Some(bytes) = read_bounded_body(response, MAX_PROBE_BODY_BYTES) {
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
                let tail = self
                    .processes
                    .lock()
                    .ok()
                    .and_then(|m| m.get(id).map(RunningLocalModel::recent_stderr_summary))
                    .unwrap_or_default();
                return Err(format_with_stderr("local_model_not_ready", tail));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn list_running_models(&self) -> Vec<Value> {
        let Ok(mut guard) = self.processes.lock() else {
            return Vec::new();
        };
        let mut exited_logs: Vec<(String, String)> = Vec::new();
        guard.retain(|id, entry| {
            if matches!(entry.child.try_wait(), Ok(Some(_))) {
                let tail = entry.recent_stderr_summary();
                if !tail.is_empty() {
                    exited_logs.push((id.clone(), tail));
                }
                false
            } else {
                true
            }
        });
        if !exited_logs.is_empty() {
            if let Ok(mut exited) = self.last_exit_stderr.lock() {
                for (id, tail) in exited_logs {
                    exited.insert(id, tail);
                }
            }
        }
        guard.values().map(RunningLocalModel::to_json).collect()
    }
}

/// Recommend open-weight local models fitted to the probed hardware memory budget.
/// Returns `{hardware, candidates, recommendationSource}` matching `LocalModelSearch.svelte`.
pub fn recommend_local_models(hardware: &Value) -> Value {
    recommend_local_models_for_source(hardware, "huggingface")
}

pub fn recommend_local_models_for_source(hardware: &Value, source: &str) -> Value {
    let unified = hardware
        .get("unifiedMemory")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let uses_accelerator = hardware["llamaBackend"].as_str() != Some("cpu");
    let gpu_bytes = hardware["gpuMemoryBytes"].as_u64().filter(|&n| uses_accelerator && n > 0);
    let budget_bytes = gpu_bytes
        .filter(|_| !unified)
        .or_else(|| hardware["memoryBytes"].as_u64())
        .unwrap_or(8 * 1024 * 1024 * 1024);

    let device = if unified && uses_accelerator {
        "unified"
    } else if gpu_bytes.is_some() {
        "gpu"
    } else {
        "cpu"
    };

    // Curated modern open-weight GGUF lineup scaled across 4GB -> 64GB+ machines.
    // Verified SHA-256 digests are included where pinned; optional empty sha256 skips digest check.
    let small = (
        "ggml-org/Qwen3.5-0.8B-GGUF",
        "Qwen3.5-0.8B-Q4_0.gguf",
        563_036_064u64,
        Some("57d1997790d1744fba5b40a7317df71ea5e2acee28c47e78f0cce39c0703f8cf"),
        1_800_000_000u64,
        262_144u64,
    );
    let (catalog_source, revision, catalog): (
        &str,
        &str,
        Vec<(&str, &str, u64, Option<&str>, u64, u64)>,
    ) = if source.eq_ignore_ascii_case("modelscope") {
        (
            "modelscope",
            "master",
            vec![
                small,
                (
                    "unsloth/Qwen3.5-4B-GGUF",
                    "Qwen3.5-4B-Q4_K_M.gguf",
                    2_740_937_888,
                    Some("00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4"),
                    5_500_000_000,
                    262_144,
                ),
                (
                    "unsloth/Qwen3.5-9B-GGUF",
                    "Qwen3.5-9B-Q4_K_M.gguf",
                    5_680_522_464,
                    Some("03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8"),
                    10_000_000_000,
                    262_144,
                ),
                (
                    "unsloth/Qwen3.8-27B-GGUF",
                    "Qwen3.8-27B-Q4_K_M.gguf",
                    16_700_000_000,
                    None,
                    22_000_000_000,
                    262_144,
                ),
                (
                    "unsloth/Qwen4-35B-A3B-GGUF",
                    "Qwen4-35B-A3B-UD-Q4_K_M.gguf",
                    36_000_000_000,
                    None,
                    44_000_000_000,
                    1_000_000,
                ),
                (
                    "unsloth/Qwen3.8-Flash-Next-GGUF",
                    "Qwen3.8-Flash-Next-Q4_K_M.gguf",
                    119_600_000_000,
                    None,
                    136_000_000_000,
                    262_144,
                ),
            ],
        )
    } else {
        (
            "huggingface",
            "main",
            vec![
                small,
                (
                    "ggml-org/Qwen3.5-4B-GGUF",
                    "Qwen3.5-4B-Q4_K_M.gguf",
                    3_032_091_584,
                    Some("217002fa8008ef4fc6d548353a3aebef055a96e6ff8e0e2c0953ef8254a89c14"),
                    5_800_000_000,
                    262_144,
                ),
                (
                    "bartowski/Qwen_Qwen3.5-9B-GGUF",
                    "Qwen_Qwen3.5-9B-Q4_K_M.gguf",
                    6_169_341_984,
                    Some("d784ce9eda1a5a7b51e8f705a9e6310844bf4f173654d115823c775fdea56d43"),
                    10_500_000_000,
                    262_144,
                ),
                (
                    "unsloth/Qwen3.8-27B-GGUF",
                    "Qwen3.8-27B-Q4_K_M.gguf",
                    16_700_000_000,
                    None,
                    22_000_000_000,
                    262_144,
                ),
                (
                    "ggml-org/Qwen4-35B-A3B-GGUF",
                    "Qwen4-35B-A3B-Q4_K_M.gguf",
                    36_000_000_000,
                    None,
                    44_000_000_000,
                    1_000_000,
                ),
                (
                    "unsloth/Qwen3.8-Flash-Next-GGUF",
                    "Qwen3.8-Flash-Next-Q4_K_M.gguf",
                    119_600_000_000,
                    None,
                    136_000_000_000,
                    262_144,
                ),
            ],
        )
    };
    let max_fit = (budget_bytes as f64 * 0.85) as u64;
    let mut candidates: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, dl_bytes, _, est_mem, _)| {
            *est_mem <= max_fit
                && hardware
                    .get("freeDiskBytes")
                    .and_then(Value::as_u64)
                    .is_none_or(|free| free >= *dl_bytes)
        })
        .map(|(repo, variant, dl_bytes, sha256, est_mem, native_ctx)| {
            let file_entry = match sha256 {
                Some(digest) => json!({ "path": variant, "bytes": dl_bytes, "sha256": digest }),
                None => json!({ "path": variant, "bytes": dl_bytes }),
            };
            let eff_ctx = effective_default_local_context(u32::try_from(*native_ctx).ok());
            let limit_reason = if eff_ctx >= DEFAULT_LOCAL_CONTEXT_TOKENS {
                "target_met"
            } else {
                "native_limit"
            };
            json!({
                "repository": repo,
                "revision": revision,
                "source": catalog_source,
                "variant": variant,
                "quantized": true,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": eff_ctx,
                "nativeContextTokens": native_ctx,
                "contextLimitReason": limit_reason,
                "plan": {
                    "engine": "llama.cpp",
                    "repository": repo,
                    "source": catalog_source,
                    "variant": variant,
                    "quantized": true,
                    "device": device,
                    "files": [file_entry]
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

/// Recommend modern open-weight models for independent vLLM serving (HuggingFace / ModelScope).
pub fn recommend_vllm_models_for_source(hardware: &Value, source: &str) -> Value {
    let unified = hardware
        .get("unifiedMemory")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let gpu_bytes = hardware["gpuMemoryBytes"].as_u64().filter(|&n| n > 0);
    let budget_bytes = if unified {
        hardware["memoryBytes"].as_u64()
    } else {
        gpu_bytes.or_else(|| hardware["memoryBytes"].as_u64())
    }
    .unwrap_or(16 * 1024 * 1024 * 1024);
    let device = if unified {
        "unified"
    } else if gpu_bytes.is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let (catalog_source, revision) = if source.eq_ignore_ascii_case("modelscope") {
        ("modelscope", "master")
    } else {
        ("huggingface", "main")
    };
    let catalog = [
        (
            "Qwen/Qwen3.5-4B-Instruct",
            "BF16",
            false,
            8_200_000_000u64,
            10_000_000_000u64,
            262_144u64,
        ),
        (
            "Qwen/Qwen3.5-9B-Instruct",
            "BF16",
            false,
            18_000_000_000u64,
            21_000_000_000u64,
            262_144u64,
        ),
        (
            "Qwen/Qwen3.8-27B-FP8",
            "FP8",
            true,
            28_000_000_000u64,
            32_000_000_000u64,
            262_144u64,
        ),
        (
            "Qwen/Qwen4-35B-A3B",
            "MoE-FP8",
            true,
            58_000_000_000u64,
            64_000_000_000u64,
            1_000_000u64,
        ),
        (
            "Qwen/Qwen3.8-Flash-Next",
            "MoE-FP8",
            true,
            188_000_000_000u64,
            200_000_000_000u64,
            262_144u64,
        ),
    ];
    let max_fit = (budget_bytes as f64 * 0.90) as u64;
    let mut candidates: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, _, dl_bytes, est_mem, _)| {
            (*est_mem <= max_fit || *est_mem <= 10_000_000_000)
                && hardware
                    .get("freeDiskBytes")
                    .and_then(Value::as_u64)
                    .is_none_or(|free| free >= *dl_bytes)
        })
        .map(|(repo, variant, quantized, dl_bytes, est_mem, native_ctx)| {
            let eff_ctx = effective_default_local_context(u32::try_from(*native_ctx).ok());
            let limit_reason = if eff_ctx >= DEFAULT_LOCAL_CONTEXT_TOKENS {
                "target_met"
            } else {
                "native_limit"
            };
            json!({
                "repository": repo,
                "revision": revision,
                "source": catalog_source,
                "variant": variant,
                "quantized": quantized,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": eff_ctx,
                "nativeContextTokens": native_ctx,
                "contextLimitReason": limit_reason,
                "plan": {
                    "engine": "vllm",
                    "repository": repo,
                    "source": catalog_source,
                    "variant": variant,
                    "quantized": quantized,
                    "device": device,
                    "files": []
                }
            })
        })
        .collect();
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
    resolve_hub_gguf_candidates_with_base(candidates, None)
}

pub fn resolve_hub_gguf_candidates_with_base(
    candidates: &[Value],
    mirror_base: Option<&str>,
) -> Vec<Value> {
    let base = mirror_base
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| env_non_empty("NOLA_HF_MIRROR"))
        .unwrap_or_else(|| "https://huggingface.co".into());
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
        let buf = read_bounded_body(response, MAX_PROBE_BODY_BYTES)?;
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
        .map(str::to_string)
        .or_else(|| env_non_empty("NOLA_HF_MIRROR"))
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
    if let Some(dir) = env_any_non_empty(&["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"]) {
        return PathBuf::from(dir);
    }
    if cfg!(target_os = "macos") {
        home.join("Library/Caches/models")
    } else {
        home.join(".nola/models")
    }
}

fn default_models_dir() -> PathBuf {
    if let Some(dir) = env_any_non_empty(&["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"]) {
        return PathBuf::from(dir);
    }
    if let Some(nola_home) = env_non_empty("NOLA_HOME") {
        return PathBuf::from(nola_home).join("models");
    }
    let home = env_any_non_empty(&["HOME", "USERPROFILE"])
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".nola/models")
}

fn allowed_model_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env_any_non_empty(&["NOLA_HOME", "HOME", "USERPROFILE"]) {
        dirs.push(acquisition_models_root(Path::new(&home)));
    }
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] {
        if let Some(val) = env_non_empty(key) {
            dirs.push(PathBuf::from(val));
        }
    }
    if let Some(nola_home) = env_non_empty("NOLA_HOME") {
        dirs.push(PathBuf::from(nola_home).join("models"));
    }
    if let Some(home) = env_any_non_empty(&["HOME", "USERPROFILE"]) {
        dirs.push(PathBuf::from(home).join(".nola/models"));
    }
    if dirs.is_empty() {
        dirs.push(default_models_dir());
    }
    dirs
}

fn reject_symlink_components(
    base: &Path,
    rel: &Path,
    err_msg: impl Fn(&Path) -> String,
) -> Result<PathBuf, String> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(err_msg(&cur));
        }
    }
    Ok(cur)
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
    reject_symlink_components(base_dir, rel, |cur| {
        format!("model destination path '{}' traverses a symlink", cur.display())
    })?;
    Ok(candidate)
}

fn validate_model_dest_path(dest_trimmed: &str) -> Result<PathBuf, String> {
    if dest_trimmed.is_empty() {
        return Err("dest_path must not be empty".into());
    }
    let raw = Path::new(dest_trimmed);
    if raw.components().any(|c| matches!(c, Component::ParentDir)) {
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
        reject_symlink_components(matched_base, rel, |cur| {
            format!("dest_path '{}' traverses a symlink", cur.display())
        })?;
    }
    let part = PathBuf::from(format!("{}.part", candidate.display()));
    if fs::symlink_metadata(&part).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "download staging file '{}' must not be a symlink",
            part.display()
        ));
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
    pub speed_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

const MAX_TRACKED_DOWNLOAD_TASKS: usize = 64;

fn is_download_active_status(status: &str) -> bool {
    matches!(status, "queued" | "downloading" | "verifying")
}

/// Resumable, SHA-256-verifying background local model downloader supporting
/// concurrent multi-model downloads with per-destination collision guards.
pub struct ModelDownloadManager {
    cancels: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    tasks: Mutex<BTreeMap<String, ModelDownloadState>>,
    active_dests: Mutex<BTreeMap<String, String>>,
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

fn sort_download_states(list: &mut [ModelDownloadState]) {
    list.sort_by(|a, b| {
        let a_active = is_download_active_status(&a.status);
        let b_active = is_download_active_status(&b.status);
        b_active
            .cmp(&a_active)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| b.started_at_ms.cmp(&a.started_at_ms))
    });
}

fn persist_download_state(
    manager_tasks: &Mutex<BTreeMap<String, ModelDownloadState>>,
    store: &Store,
    state: &ModelDownloadState,
) {
    let mut snapshot: Vec<ModelDownloadState> = Vec::new();
    if let Ok(mut guard) = manager_tasks.lock() {
        guard.insert(state.download_id.clone(), state.clone());
        if guard.len() > MAX_TRACKED_DOWNLOAD_TASKS {
            let mut finished: Vec<(String, i64)> = guard
                .iter()
                .filter(|(_, s)| !is_download_active_status(&s.status))
                .map(|(k, s)| (k.clone(), s.updated_at_ms))
                .collect();
            finished.sort_by_key(|(_, ts)| *ts);
            let excess = guard.len().saturating_sub(MAX_TRACKED_DOWNLOAD_TASKS);
            for (old_id, _) in finished.into_iter().take(excess) {
                guard.remove(&old_id);
            }
        }
        snapshot.extend(guard.values().cloned());
    }
    sort_download_states(&mut snapshot);
    if let Ok(val) = serde_json::to_value(state) {
        let _ = store.set_kv(&format!("local_model_download:{}", state.download_id), &val);
    }
    if let Some(primary) = snapshot.first() {
        if let Ok(val) = serde_json::to_value(primary) {
            let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &val);
        }
    } else if let Ok(val) = serde_json::to_value(state) {
        let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &val);
    }
    if let Ok(all_val) = serde_json::to_value(&snapshot) {
        let _ = store.set_kv(KV_MODEL_DOWNLOADS_V2, &all_val);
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
            tasks: Mutex::new(BTreeMap::new()),
            active_dests: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ModelDownloadManager> = OnceLock::new();
        GLOBAL.get_or_init(ModelDownloadManager::new)
    }

    /// Return all in-memory tracked download tasks (active first, then newest first).
    pub fn list_downloads(&self) -> Vec<ModelDownloadState> {
        let mut out: Vec<ModelDownloadState> = self
            .tasks
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        sort_download_states(&mut out);
        out
    }

    /// Return all tracked download tasks merging persisted KV state with live in-memory state.
    pub fn list_downloads_with_store(&self, store: &Store) -> Vec<ModelDownloadState> {
        let mut by_id: BTreeMap<String, ModelDownloadState> = BTreeMap::new();
        if let Ok(Some(raw)) = store.get_kv(KV_MODEL_DOWNLOADS_V2) {
            if let Ok(persisted) = serde_json::from_value::<Vec<ModelDownloadState>>(raw) {
                for st in persisted {
                    by_id.insert(st.download_id.clone(), st);
                }
            }
        } else if let Ok(Some(raw)) = store.get_kv(KV_MODEL_DOWNLOAD_STATUS) {
            if let Ok(st) = serde_json::from_value::<ModelDownloadState>(raw) {
                if st.status != "idle" && !st.download_id.is_empty() {
                    by_id.insert(st.download_id.clone(), st);
                }
            }
        }
        if let Ok(guard) = self.tasks.lock() {
            for (k, v) in guard.iter() {
                by_id.insert(k.clone(), v.clone());
            }
        }
        let mut out: Vec<ModelDownloadState> = by_id.into_values().collect();
        sort_download_states(&mut out);
        out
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
        let dest_key = dest_path.display().to_string();
        let part_path = PathBuf::from(format!("{dest_key}.part"));

        let download_id = plan
            .id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(new_id);

        // Guard against two concurrent downloads colliding on the same destination / .part file.
        {
            let mut dest_guard = self
                .active_dests
                .lock()
                .map_err(|_| "download manager lock poisoned".to_string())?;
            if let Some(existing_id) = dest_guard.get(&dest_key).cloned() {
                if let Ok(tasks_guard) = self.tasks.lock() {
                    if let Some(existing) = tasks_guard.get(&existing_id) {
                        if is_download_active_status(&existing.status) {
                            return Ok(existing.clone());
                        }
                    }
                }
            }
            dest_guard.insert(dest_key.clone(), download_id.clone());
        }

        let existing_bytes = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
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
            dest_path: dest_key.clone(),
            part_path: part_path.display().to_string(),
            status: "downloading".into(),
            downloaded_bytes: existing_bytes,
            total_bytes: plan.expected_bytes,
            percent: compute_percent(existing_bytes, plan.expected_bytes),
            speed_bytes_per_sec: None,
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
        persist_download_state(&self.tasks, store, &initial_state);

        let store_bg = store.clone();
        let mut state_bg = initial_state.clone();
        let plan_bg = plan;
        let dest_key_bg = dest_key.clone();
        let spawn_res = std::thread::Builder::new()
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
                        persist_download_state(&self.tasks, &store_bg, &state_bg);

                        let mut buf = [0u8; 65_536];
                        let mut since_flush_bytes = 0u64;
                        let mut last_persist = Instant::now();
                        let transfer_start = Instant::now();
                        let start_bytes = state_bg.downloaded_bytes;
                        loop {
                            if cancel_flag.load(Ordering::Relaxed) {
                                state_bg.status = "cancelled".into();
                                state_bg.speed_bytes_per_sec = None;
                                state_bg.updated_at_ms = now_ms();
                                persist_download_state(&self.tasks, &store_bg, &state_bg);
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
                                let elapsed = transfer_start.elapsed().as_secs_f64();
                                if elapsed > 0.05 {
                                    let session_bytes =
                                        state_bg.downloaded_bytes.saturating_sub(start_bytes);
                                    state_bg.speed_bytes_per_sec =
                                        Some((session_bytes as f64 / elapsed) as u64);
                                }
                                state_bg.updated_at_ms = now_ms();
                                persist_download_state(&self.tasks, &store_bg, &state_bg);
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
                        state_bg.speed_bytes_per_sec = None;
                        state_bg.updated_at_ms = now_ms();
                        persist_download_state(&self.tasks, &store_bg, &state_bg);
                        return Ok(());
                    }

                    // Verification phase
                    state_bg.status = "verifying".into();
                    state_bg.speed_bytes_per_sec = None;
                    state_bg.percent = compute_percent(
                        state_bg.downloaded_bytes,
                        state_bg.total_bytes.or(Some(state_bg.downloaded_bytes)),
                    );
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.tasks, &store_bg, &state_bg);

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
                    let dest_path_str = dest_path.display().to_string();
                    let existing_id = store_bg
                        .list_module_records::<LocalModelRecord>(KIND_LOCAL_MODEL)
                        .ok()
                        .and_then(|recs| {
                            recs.into_iter()
                                .find(|r| r.path.as_deref() == Some(dest_path_str.as_str()))
                                .map(|r| r.id)
                        });
                    let model_rec = LocalModelRecord {
                        id: existing_id.unwrap_or_else(new_id),
                        name: plan_bg.name.clone(),
                        engine: plan_bg.engine.clone(),
                        path: Some(dest_path_str),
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
                    state_bg.speed_bytes_per_sec = None;
                    state_bg.model_id = Some(model_rec.id);
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.tasks, &store_bg, &state_bg);
                    Ok(())
                })();

                if let Err(err) = outcome {
                    state_bg.status = "failed".into();
                    state_bg.speed_bytes_per_sec = None;
                    state_bg.error = Some(err);
                    state_bg.updated_at_ms = now_ms();
                    persist_download_state(&self.tasks, &store_bg, &state_bg);
                }
                if let Ok(mut guard) = self.cancels.lock() {
                    guard.remove(&state_bg.download_id);
                }
                if let Ok(mut dest_guard) = self.active_dests.lock() {
                    if dest_guard.get(&dest_key_bg).map(String::as_str)
                        == Some(state_bg.download_id.as_str())
                    {
                        dest_guard.remove(&dest_key_bg);
                    }
                }
            });

        if let Err(e) = spawn_res {
            if let Ok(mut guard) = self.cancels.lock() {
                guard.remove(&download_id);
            }
            if let Ok(mut dest_guard) = self.active_dests.lock() {
                if dest_guard.get(&dest_key).map(String::as_str) == Some(download_id.as_str()) {
                    dest_guard.remove(&dest_key);
                }
            }
            return Err(format!("failed to spawn download thread: {e}"));
        }

        Ok(initial_state)
    }

    /// Cooperatively cancel an active download by ID (or the most recent active download
    /// when `download_id` is `None`), preserving `.part` for resume.
    pub fn cancel_download(&self, store: &Store, download_id: Option<&str>) -> Result<Value, String> {
        let target_id = download_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                self.list_downloads()
                    .into_iter()
                    .find(|d| is_download_active_status(&d.status))
                    .map(|d| d.download_id)
            })
            .unwrap_or_default();

        let mut found = false;
        if !target_id.is_empty() {
            if let Ok(guard) = self.cancels.lock() {
                if let Some(flag) = guard.get(&target_id) {
                    flag.store(true, Ordering::Relaxed);
                    found = true;
                }
            }
            let updated_mem = if let Ok(mut guard) = self.tasks.lock() {
                if let Some(st) = guard.get_mut(&target_id) {
                    if is_download_active_status(&st.status) {
                        st.status = "cancelled".into();
                        st.speed_bytes_per_sec = None;
                        st.updated_at_ms = now_ms();
                        Some(st.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(st) = updated_mem {
                persist_download_state(&self.tasks, store, &st);
            } else if let Ok(Some(mut st)) = store.get_kv(&format!("local_model_download:{target_id}")) {
                if let Some(obj) = st.as_object_mut() {
                    if obj.get("status").and_then(|v| v.as_str()) == Some("downloading") {
                        obj.insert("status".into(), json!("cancelled"));
                        obj.insert("updatedAtMs".into(), json!(now_ms()));
                        let _ = store.set_kv(&format!("local_model_download:{target_id}"), &st);
                        let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &st);
                    }
                }
            }
        }
        Ok(json!({
            "downloadId": target_id,
            "cancelRequested": found
        }))
    }

    /// Return the latest download status (preferring most recent active live task, falling back to KV).
    pub fn current_status(&self, store: &Store) -> Value {
        let live = self.list_downloads();
        if let Some(primary) = live.first() {
            if let Ok(v) = serde_json::to_value(primary) {
                return v;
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

const LLAMA_CPP_RELEASE_TAG: &str = "b9631";
const LLAMA_CPP_CUDA_VERSION: &str = "13.3";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlamaRuntimeVariant {
    pub id: String,
    pub label: String,
    pub os: String,
    pub arch: String,
    pub backend: String,
    pub recommended: bool,
    pub assets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManagedRuntimeMeta {
    variant: String,
    backend: String,
    #[serde(rename = "releaseTag")]
    release_tag: String,
    #[serde(rename = "installedAt")]
    installed_at: i64,
}

fn llama_cpp_release_tag() -> String {
    env_non_empty("NOLA_LLAMA_RELEASE_TAG").unwrap_or_else(|| LLAMA_CPP_RELEASE_TAG.to_string())
}

fn llama_cpp_cuda_version() -> String {
    env_non_empty("NOLA_LLAMA_CUDA_VERSION").unwrap_or_else(|| LLAMA_CPP_CUDA_VERSION.to_string())
}

fn detect_gpu_vendor_flags(hardware: &Value) -> (bool, bool) {
    let gpu = hardware
        .get("gpu")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let has_nvidia = gpu.contains("nvidia")
        || gpu.contains("geforce")
        || gpu.contains("rtx")
        || gpu.contains("quadro")
        || gpu.contains("tesla");
    let has_amd_or_intel = gpu.contains("radeon") || gpu.contains("amd") || gpu.contains("intel");
    (has_nvidia, has_amd_or_intel)
}

fn read_managed_runtime_meta(engine: &str) -> Option<ManagedRuntimeMeta> {
    let meta_path = managed_engine_runtime_dir(engine).join("runtime-meta.json");
    let raw = fs::read_to_string(meta_path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn available_llama_cpp_variants_for(
    os: &str,
    arch: &str,
    has_nvidia: bool,
    has_amd_or_intel_gpu: bool,
) -> Vec<LlamaRuntimeVariant> {
    let tag = llama_cpp_release_tag();
    let cuda_ver = llama_cpp_cuda_version();
    match (os, arch) {
        ("macos", "aarch64") => vec![LlamaRuntimeVariant {
            id: "macos-arm64-metal".to_string(),
            label: "macOS Apple Silicon (Metal)".to_string(),
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
            backend: "metal".to_string(),
            recommended: true,
            assets: vec![format!("llama-{tag}-bin-macos-arm64.tar.gz")],
        }],
        ("macos", "x86_64") => vec![LlamaRuntimeVariant {
            id: "macos-x64-cpu".to_string(),
            label: "macOS Intel x64 (CPU)".to_string(),
            os: "macos".to_string(),
            arch: "x86_64".to_string(),
            backend: "cpu".to_string(),
            recommended: true,
            assets: vec![format!("llama-{tag}-bin-macos-x64.tar.gz")],
        }],
        ("windows", "x86_64") => vec![
            LlamaRuntimeVariant {
                id: "win-x64-cuda".to_string(),
                label: format!("Windows x64 (NVIDIA CUDA {cuda_ver})"),
                os: "windows".to_string(),
                arch: "x86_64".to_string(),
                backend: "cuda".to_string(),
                recommended: has_nvidia,
                assets: vec![
                    format!("llama-{tag}-bin-win-cuda-{cuda_ver}-x64.zip"),
                    format!("cudart-llama-bin-win-cuda-{cuda_ver}-x64.zip"),
                ],
            },
            LlamaRuntimeVariant {
                id: "win-x64-vulkan".to_string(),
                label: "Windows x64 (Vulkan GPU)".to_string(),
                os: "windows".to_string(),
                arch: "x86_64".to_string(),
                backend: "vulkan".to_string(),
                recommended: !has_nvidia && has_amd_or_intel_gpu,
                assets: vec![format!("llama-{tag}-bin-win-vulkan-x64.zip")],
            },
            LlamaRuntimeVariant {
                id: "win-x64-cpu".to_string(),
                label: "Windows x64 (CPU)".to_string(),
                os: "windows".to_string(),
                arch: "x86_64".to_string(),
                backend: "cpu".to_string(),
                recommended: !has_nvidia && !has_amd_or_intel_gpu,
                assets: vec![format!("llama-{tag}-bin-win-cpu-x64.zip")],
            },
        ],
        ("windows", "aarch64") => vec![LlamaRuntimeVariant {
            id: "win-arm64-cpu".to_string(),
            label: "Windows ARM64 (CPU)".to_string(),
            os: "windows".to_string(),
            arch: "aarch64".to_string(),
            backend: "cpu".to_string(),
            recommended: true,
            assets: vec![format!("llama-{tag}-bin-win-cpu-arm64.zip")],
        }],
        ("linux", "x86_64") => vec![
            LlamaRuntimeVariant {
                id: "linux-x64-vulkan".to_string(),
                label: "Linux x64 (Vulkan)".to_string(),
                os: "linux".to_string(),
                arch: "x86_64".to_string(),
                backend: "vulkan".to_string(),
                recommended: has_nvidia || has_amd_or_intel_gpu,
                assets: vec![format!("llama-{tag}-bin-ubuntu-vulkan-x64.tar.gz")],
            },
            LlamaRuntimeVariant {
                id: "linux-x64-cpu".to_string(),
                label: "Linux x64 (CPU)".to_string(),
                os: "linux".to_string(),
                arch: "x86_64".to_string(),
                backend: "cpu".to_string(),
                recommended: !(has_nvidia || has_amd_or_intel_gpu),
                assets: vec![format!("llama-{tag}-bin-ubuntu-x64.tar.gz")],
            },
        ],
        ("linux", "aarch64") => vec![LlamaRuntimeVariant {
            id: "linux-arm64-cpu".to_string(),
            label: "Linux ARM64 (CPU)".to_string(),
            os: "linux".to_string(),
            arch: "aarch64".to_string(),
            backend: "cpu".to_string(),
            recommended: true,
            assets: vec![format!("llama-{tag}-bin-ubuntu-arm64.tar.gz")],
        }],
        _ => Vec::new(),
    }
}

pub fn available_llama_cpp_variants() -> Vec<LlamaRuntimeVariant> {
    let hw = probe_hardware();
    let (has_nvidia, has_amd_or_intel) = detect_gpu_vendor_flags(&hw);
    available_llama_cpp_variants_for(
        std::env::consts::OS,
        std::env::consts::ARCH,
        has_nvidia,
        has_amd_or_intel,
    )
}

/// Live progress state for managed local engine runtime installation (`llama.cpp`, `vllm`, `mlx`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSetupState {
    pub task_id: String,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub status: String,
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: f64,
    pub speed_bytes_per_sec: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

impl EngineSetupState {
    pub fn idle(engine: &str) -> Self {
        Self {
            task_id: String::new(),
            engine: engine.to_string(),
            variant: None,
            status: "idle".into(),
            phase: "idle".into(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: 0.0,
            speed_bytes_per_sec: 0,
            message: None,
            error: None,
            started_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "downloading" | "verifying" | "extracting")
    }
}

/// Singleton manager tracking asynchronous managed engine runtime setup progress and cancellation.
pub struct ManagedEngineSetupManager {
    state: Mutex<EngineSetupState>,
    cancel_flag: Mutex<Option<Arc<AtomicBool>>>,
}

impl Default for ManagedEngineSetupManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ManagedEngineSetupManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(EngineSetupState::idle("llama.cpp")),
            cancel_flag: Mutex::new(None),
        }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ManagedEngineSetupManager> = OnceLock::new();
        GLOBAL.get_or_init(ManagedEngineSetupManager::new)
    }

    pub fn current_status(&self) -> EngineSetupState {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| EngineSetupState::idle("llama.cpp"))
    }

    pub fn cancel(&self) -> EngineSetupState {
        if let Ok(guard) = self.cancel_flag.lock() {
            if let Some(flag) = guard.as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        }
        if let Ok(mut st) = self.state.lock() {
            if st.is_active() {
                st.status = "cancelled".into();
                st.phase = "cancelled".into();
                st.speed_bytes_per_sec = 0;
                st.message = Some("Engine installation cancelled".into());
                st.updated_at_ms = now_ms();
            }
            return st.clone();
        }
        EngineSetupState::idle("llama.cpp")
    }

    fn update_state(&self, f: impl FnOnce(&mut EngineSetupState)) {
        if let Ok(mut st) = self.state.lock() {
            f(&mut st);
            st.updated_at_ms = now_ms();
        }
    }

    pub fn start_async(
        &'static self,
        engine: &str,
        opt_in_install: bool,
        variant: Option<&str>,
    ) -> EngineSetupState {
        let probed = probe_engine_status(engine);
        let canonical = probed
            .get("engine")
            .and_then(|v| v.as_str())
            .unwrap_or(engine)
            .to_string();
        let requested_variant = variant.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);

        // If already running, return current active state without spawning a duplicate install.
        if let Ok(st) = self.state.lock() {
            if st.is_active() {
                return st.clone();
            }
        }

        let ready = probed.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
        let managed = probed.get("managed").and_then(|v| v.as_bool()).unwrap_or(false);
        let installed_variant = probed.get("installedVariant").and_then(|v| v.as_str());
        let wants_variant_switch = canonical == "llama.cpp"
            && opt_in_install
            && requested_variant.is_some()
            && (!managed
                || installed_variant
                    .map(|cur| !cur.eq_ignore_ascii_case(requested_variant.as_deref().unwrap_or("")))
                    .unwrap_or(true));

        let now = now_ms();
        if ready && !wants_variant_switch {
            let done = EngineSetupState {
                task_id: new_id(),
                engine: canonical,
                variant: installed_variant.map(ToString::to_string).or(requested_variant),
                status: "completed".into(),
                phase: "completed".into(),
                downloaded_bytes: 0,
                total_bytes: None,
                percent: 100.0,
                speed_bytes_per_sec: 0,
                message: probed
                    .get("message")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .or_else(|| Some("Engine already ready".into())),
                error: None,
                started_at_ms: now,
                updated_at_ms: now,
            };
            if let Ok(mut st) = self.state.lock() {
                *st = done.clone();
            }
            return done;
        }

        if !opt_in_install {
            let idle = EngineSetupState::idle(&canonical);
            if let Ok(mut st) = self.state.lock() {
                *st = idle.clone();
            }
            return idle;
        }

        let task_id = new_id();
        let initial = EngineSetupState {
            task_id: task_id.clone(),
            engine: canonical.clone(),
            variant: requested_variant.clone(),
            status: "downloading".into(),
            phase: "downloading".into(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: 0.0,
            speed_bytes_per_sec: 0,
            message: Some(format!("Starting {canonical} runtime installation")),
            error: None,
            started_at_ms: now,
            updated_at_ms: now,
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut st) = self.state.lock() {
            *st = initial.clone();
        }
        if let Ok(mut cf) = self.cancel_flag.lock() {
            *cf = Some(Arc::clone(&cancel_flag));
        }

        let task_id_bg = task_id.clone();
        let canonical_bg = canonical.clone();
        let variant_bg = requested_variant.clone();
        let spawn_res = std::thread::Builder::new()
            .name(format!("nola-engine-setup-{}", &task_id[..task_id.len().min(8)]))
            .spawn(move || {
                let is_cancelled = || cancel_flag.load(Ordering::Relaxed);
                if canonical_bg == "llama.cpp" {
                    let res = install_managed_llama_cpp_runtime_variant_with_progress(
                        variant_bg.as_deref(),
                        Some(&cancel_flag),
                        Some(&|phase: &str, downloaded: u64, total: Option<u64>, speed: u64, msg: Option<&str>| {
                            self.update_state(|st| {
                                if st.task_id != task_id_bg {
                                    return;
                                }
                                st.status = phase.to_string();
                                st.phase = phase.to_string();
                                st.downloaded_bytes = downloaded;
                                if total.is_some() {
                                    st.total_bytes = total;
                                }
                                st.percent = compute_percent(downloaded, st.total_bytes);
                                st.speed_bytes_per_sec = speed;
                                if let Some(m) = msg {
                                    st.message = Some(m.to_string());
                                }
                            });
                        }),
                    );
                    match res {
                        Ok((_bin_path, installed_var)) => {
                            let post = probe_engine_status(&canonical_bg);
                            let post_ready =
                                post.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
                            self.update_state(|st| {
                                if st.task_id != task_id_bg {
                                    return;
                                }
                                st.variant = Some(installed_var.id);
                                st.speed_bytes_per_sec = 0;
                                if post_ready {
                                    st.status = "completed".into();
                                    st.phase = "completed".into();
                                    st.percent = 100.0;
                                    st.error = None;
                                    st.message = post
                                        .get("message")
                                        .and_then(|v| v.as_str())
                                        .map(ToString::to_string)
                                        .or_else(|| Some("llama.cpp runtime installed".into()));
                                } else {
                                    let err_msg = post
                                        .get("message")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("llama.cpp runtime installed but binary is not ready")
                                        .to_string();
                                    st.status = "failed".into();
                                    st.phase = "failed".into();
                                    st.error = Some(err_msg.clone());
                                    st.message = Some(err_msg);
                                }
                            });
                        }
                        Err(err) => {
                            self.update_state(|st| {
                                if st.task_id != task_id_bg {
                                    return;
                                }
                                st.speed_bytes_per_sec = 0;
                                if is_cancelled() || err == "cancelled" {
                                    st.status = "cancelled".into();
                                    st.phase = "cancelled".into();
                                    st.error = None;
                                    st.message = Some("Engine installation cancelled".into());
                                } else {
                                    st.status = "failed".into();
                                    st.phase = "failed".into();
                                    st.error = Some(err.clone());
                                    st.message =
                                        Some(format!("Managed llama.cpp runtime install failed: {err}"));
                                }
                            });
                        }
                    }
                } else {
                    let setup = run_engine_setup_with_opt_in_and_variant(
                        &canonical_bg,
                        true,
                        variant_bg.as_deref(),
                    );
                    let post_ready = setup.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
                    let err_opt = setup
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let msg_opt = setup
                        .get("message")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string);
                    self.update_state(|st| {
                        if st.task_id != task_id_bg {
                            return;
                        }
                        st.speed_bytes_per_sec = 0;
                        if is_cancelled() {
                            st.status = "cancelled".into();
                            st.phase = "cancelled".into();
                            st.error = None;
                            st.message = Some("Engine installation cancelled".into());
                        } else if post_ready && err_opt.is_none() {
                            st.status = "completed".into();
                            st.phase = "completed".into();
                            st.percent = 100.0;
                            st.error = None;
                            st.message = msg_opt.or_else(|| Some("Engine installed".into()));
                        } else {
                            let err_str = err_opt.unwrap_or_else(|| {
                                msg_opt
                                    .clone()
                                    .unwrap_or_else(|| format!("Failed to install {canonical_bg}"))
                            });
                            st.status = "failed".into();
                            st.phase = "failed".into();
                            st.error = Some(err_str);
                            st.message = msg_opt;
                        }
                    });
                }
                if let Ok(mut cf) = self.cancel_flag.lock() {
                    *cf = None;
                }
            });

        if let Err(e) = spawn_res {
            let err_msg = format!("failed to spawn engine setup thread: {e}");
            self.update_state(|st| {
                st.status = "failed".into();
                st.phase = "failed".into();
                st.error = Some(err_msg.clone());
                st.message = Some(err_msg);
            });
            if let Ok(mut cf) = self.cancel_flag.lock() {
                *cf = None;
            }
            return self.current_status();
        }

        initial
    }
}

pub fn start_managed_engine_setup_async(
    engine: &str,
    opt_in_install: bool,
    variant: Option<&str>,
) -> EngineSetupState {
    ManagedEngineSetupManager::global().start_async(engine, opt_in_install, variant)
}

pub fn current_engine_setup_status() -> EngineSetupState {
    ManagedEngineSetupManager::global().current_status()
}

pub fn cancel_managed_engine_setup() -> EngineSetupState {
    ManagedEngineSetupManager::global().cancel()
}

fn install_managed_llama_cpp_runtime_variant(
    variant_id: Option<&str>,
) -> Result<(PathBuf, LlamaRuntimeVariant), String> {
    install_managed_llama_cpp_runtime_variant_with_progress(variant_id, None, None)
}

type EngineSetupProgressCallback<'a> =
    &'a dyn Fn(&str, u64, Option<u64>, u64, Option<&str>);

fn install_managed_llama_cpp_runtime_variant_with_progress(
    variant_id: Option<&str>,
    cancel_flag: Option<&AtomicBool>,
    progress: Option<EngineSetupProgressCallback<'_>>,
) -> Result<(PathBuf, LlamaRuntimeVariant), String> {
    let is_cancelled = || cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed));
    let report = |phase: &str, downloaded: u64, total: Option<u64>, speed: u64, msg: Option<&str>| {
        if let Some(cb) = progress {
            cb(phase, downloaded, total, speed, msg);
        }
    };
    let available = available_llama_cpp_variants();
    if available.is_empty() {
        return Err("unsupported_platform_for_llama_cpp_download".to_string());
    }
    let requested = variant_id.map(str::trim).filter(|s| !s.is_empty());
    let variant = match requested {
        Some(req_id) => available
            .iter()
            .find(|v| v.id.eq_ignore_ascii_case(req_id))
            .cloned()
            .ok_or_else(|| {
                let ids: Vec<&str> = available.iter().map(|v| v.id.as_str()).collect();
                format!(
                    "unknown llama.cpp runtime variant '{req_id}'; available variants: {}",
                    ids.join(", ")
                )
            })?,
        None => available
            .iter()
            .find(|v| v.recommended)
            .or_else(|| available.first())
            .cloned()
            .ok_or_else(|| "unsupported_platform_for_llama_cpp_download".to_string())?,
    };

    let base = env_non_empty("NOLA_LLAMA_RELEASE_BASE")
        .unwrap_or_else(|| "https://github.com/ggml-org/llama.cpp/releases/download".to_string());
    let tag = llama_cpp_release_tag();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| format!("http client build failed: {e}"))?;

    let runtime_dir = managed_engine_runtime_dir("llama.cpp");
    if let Some(parent) = runtime_dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create runtime parent dir {}: {e}", parent.display()))?;
    }
    let staging_dir = runtime_dir.with_file_name(format!("llama.cpp.staging-{}", new_id()));
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("failed to create staging dir {}: {e}", staging_dir.display()))?;

    let mut staged_archives: Vec<(PathBuf, bool)> = Vec::new();
    let mut cumulative_downloaded: u64 = 0;
    let mut cumulative_total: Option<u64> = None;
    let download_started = Instant::now();
    const MAX_ASSET_BYTES: u64 = 1024 * 1024 * 1024;
    let download_res: Result<(), String> = (|| {
        for (idx, asset) in variant.assets.iter().enumerate() {
            if is_cancelled() {
                return Err("cancelled".to_string());
            }
            let url = format!("{}/{}/{}", base.trim_end_matches('/'), tag, asset);
            let parsed = Url::parse(&url).map_err(|e| format!("invalid release url: {e}"))?;
            let resp = client
                .get(parsed)
                .send()
                .map_err(|e| format!("failed to download llama.cpp release ({url}): {e}"))?;
            if !resp.status().is_success() {
                return Err(format!(
                    "llama.cpp release HTTP {} for {url}",
                    resp.status().as_u16()
                ));
            }
            if let Some(cl) = resp.content_length() {
                cumulative_total = Some(cumulative_total.unwrap_or(0).saturating_add(cl));
            }
            let dl_msg = format!("Downloading {asset}");
            report(
                "downloading",
                cumulative_downloaded,
                cumulative_total,
                0,
                Some(&dl_msg),
            );
            let is_zip = asset.ends_with(".zip");
            let archive_path = staging_dir.join(if is_zip {
                format!("llama-release-{idx}.zip")
            } else {
                format!("llama-release-{idx}.tar.gz")
            });
            {
                let mut out = fs::File::create(&archive_path)
                    .map_err(|e| format!("failed to write archive: {e}"))?;
                let mut limited = resp.take(MAX_ASSET_BYTES);
                let mut buf = [0u8; 65_536];
                let mut since_report_bytes = 0u64;
                let mut last_report = Instant::now();
                loop {
                    if is_cancelled() {
                        return Err("cancelled".to_string());
                    }
                    let n = limited
                        .read(&mut buf)
                        .map_err(|e| format!("failed to read archive stream: {e}"))?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n])
                        .map_err(|e| format!("failed to save archive: {e}"))?;
                    cumulative_downloaded = cumulative_downloaded.saturating_add(n as u64);
                    since_report_bytes = since_report_bytes.saturating_add(n as u64);
                    if since_report_bytes >= 131_072
                        || last_report.elapsed() >= Duration::from_millis(150)
                    {
                        let elapsed = download_started.elapsed().as_secs_f64();
                        let speed = if elapsed > 0.05 {
                            (cumulative_downloaded as f64 / elapsed) as u64
                        } else {
                            0
                        };
                        report(
                            "downloading",
                            cumulative_downloaded,
                            cumulative_total,
                            speed,
                            Some(&dl_msg),
                        );
                        since_report_bytes = 0;
                        last_report = Instant::now();
                    }
                }
                out.flush()
                    .map_err(|e| format!("failed to flush archive: {e}"))?;
            }
            staged_archives.push((archive_path, is_zip));
        }
        Ok(())
    })();

    if let Err(err) = download_res {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    if is_cancelled() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err("cancelled".to_string());
    }

    report(
        "verifying",
        cumulative_downloaded,
        cumulative_total.or(Some(cumulative_downloaded)),
        0,
        Some("Verifying downloaded llama.cpp archive"),
    );
    for (archive_path, _) in &staged_archives {
        if is_cancelled() {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err("cancelled".to_string());
        }
        let size = fs::metadata(archive_path)
            .map(|m| m.len())
            .unwrap_or(0);
        if size == 0 {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(format!(
                "downloaded archive {} is empty",
                archive_path.display()
            ));
        }
    }

    report(
        "extracting",
        cumulative_downloaded,
        cumulative_total.or(Some(cumulative_downloaded)),
        0,
        Some("Extracting llama.cpp runtime"),
    );

    // Clean any previous managed runtime files before extracting the new variant so
    // switching CPU <-> CUDA <-> Vulkan never leaves stale DLLs or shared libraries.
    if runtime_dir.exists() {
        if let Err(e) = fs::remove_dir_all(&runtime_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(format!(
                "failed to clean previous runtime dir {}: {e}",
                runtime_dir.display()
            ));
        }
    }
    if let Err(e) = fs::create_dir_all(&runtime_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(format!(
            "failed to create runtime dir {}: {e}",
            runtime_dir.display()
        ));
    }

    for (archive_path, is_zip) in &staged_archives {
        if is_cancelled() {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err("cancelled".to_string());
        }
        let extract_status = if *is_zip {
            #[cfg(windows)]
            {
                Command::new("tar.exe")
                    .args(["-xf"])
                    .arg(archive_path)
                    .arg("-C")
                    .arg(&runtime_dir)
                    .status()
            }
            #[cfg(not(windows))]
            {
                Command::new("unzip")
                    .args(["-o", "-q"])
                    .arg(archive_path)
                    .arg("-d")
                    .arg(&runtime_dir)
                    .status()
            }
        } else {
            Command::new("tar")
                .args(["-xzf"])
                .arg(archive_path)
                .arg("-C")
                .arg(&runtime_dir)
                .status()
        };
        match extract_status {
            Ok(st) if st.success() => {}
            Ok(st) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(format!("extract exited with status {:?}", st.code()));
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(format!("failed to extract archive: {e}"));
            }
        }
    }
    let _ = fs::remove_dir_all(&staging_dir);

    #[cfg(unix)]
    if let Some(bin) = find_managed_engine_binary("llama.cpp") {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bin, fs::Permissions::from_mode(0o755));
    }
    let bin_path = find_managed_engine_binary("llama.cpp")
        .ok_or_else(|| "llama-server binary not found after extracting release".to_string())?;

    let meta = ManagedRuntimeMeta {
        variant: variant.id.clone(),
        backend: variant.backend.clone(),
        release_tag: tag,
        installed_at: now_ms(),
    };
    let meta_path = runtime_dir.join("runtime-meta.json");
    let meta_bytes = serde_json::to_vec_pretty(&meta)
        .map_err(|e| format!("failed to serialize runtime-meta.json: {e}"))?;
    fs::write(&meta_path, meta_bytes)
        .map_err(|e| format!("failed to write {}: {e}", meta_path.display()))?;

    Ok((bin_path, variant))
}

/// Remove a managed engine runtime directory cleanly and return updated engine status.
pub fn remove_managed_engine_runtime(engine: &str) -> Result<Value, String> {
    let lower = engine.trim().to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "llama.cpp" | "llama-server" | "llama" => "llama.cpp",
        "vllm" => "vllm",
        "mlx" | "mlx_lm" | "mlx_lm.server" => "mlx",
        _ => {
            return Err(format!(
                "engine '{engine}' does not have a managed runtime directory"
            ));
        }
    };
    let runtime_dir = managed_engine_runtime_dir(canonical);
    if runtime_dir.exists() {
        fs::remove_dir_all(&runtime_dir).map_err(|e| {
            format!(
                "failed to remove managed runtime {}: {e}",
                runtime_dir.display()
            )
        })?;
    }
    Ok(probe_engine_status(canonical))
}

fn install_managed_python_venv_engine(
    canonical: &str,
    package: &str,
) -> Result<(String, std::process::Output), String> {
    let runtime_dir = managed_engine_runtime_dir(canonical);
    let venv_dir = runtime_dir.join("venv");
    fs::create_dir_all(&runtime_dir)
        .map_err(|e| format!("failed to create runtime dir {}: {e}", runtime_dir.display()))?;
    if let Some(uv) = find_binary_on_path("uv") {
        if !venv_dir.exists() {
            let st = Command::new(&uv)
                .arg("venv")
                .arg(&venv_dir)
                .status()
                .map_err(|e| format!("failed to create venv via uv: {e}"))?;
            if !st.success() {
                return Err(format!("uv venv exited with {:?}", st.code()));
            }
        }
        let venv_python = if cfg!(windows) {
            venv_dir.join("Scripts").join("python.exe")
        } else {
            venv_dir.join("bin").join("python")
        };
        let out = Command::new(&uv)
            .args(["pip", "install", "--python"])
            .arg(&venv_python)
            .arg(package)
            .output()
            .map_err(|e| format!("failed to execute uv pip install: {e}"))?;
        return Ok((format!("uv pip install --python {} {package}", venv_python.display()), out));
    }
    let py = find_binary_on_path("python3")
        .or_else(|| find_binary_on_path("python"))
        .ok_or_else(|| "python3 not found on PATH".to_string())?;
    if !venv_dir.exists() {
        let st = Command::new(&py)
            .args(["-m", "venv"])
            .arg(&venv_dir)
            .status()
            .map_err(|e| format!("failed to create venv via python3: {e}"))?;
        if !st.success() {
            return Err(format!("python3 -m venv exited with {:?}", st.code()));
        }
    }
    let venv_pip = if cfg!(windows) {
        venv_dir.join("Scripts").join("pip.exe")
    } else {
        venv_dir.join("bin").join("pip")
    };
    let out = Command::new(&venv_pip)
        .args(["install", package])
        .output()
        .map_err(|e| format!("failed to execute venv pip install: {e}"))?;
    Ok((format!("{} install {package}", venv_pip.display()), out))
}

pub fn run_engine_setup_with_opt_in(engine: &str, opt_in_install: bool) -> Value {
    run_engine_setup_with_opt_in_and_variant(engine, opt_in_install, None)
}

pub fn run_engine_setup_with_opt_in_and_variant(
    engine: &str,
    opt_in_install: bool,
    variant: Option<&str>,
) -> Value {
    let probed = probe_engine_status(engine);
    let canonical = probed
        .get("engine")
        .and_then(|v| v.as_str())
        .unwrap_or(engine)
        .to_string();
    let ready = probed.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
    let managed = probed.get("managed").and_then(|v| v.as_bool()).unwrap_or(false);
    let requested_variant = variant.map(str::trim).filter(|s| !s.is_empty());
    let installed_variant = probed.get("installedVariant").and_then(|v| v.as_str());
    let wants_variant_switch = canonical == "llama.cpp"
        && opt_in_install
        && requested_variant.is_some()
        && (!managed
            || installed_variant
                .map(|cur| !cur.eq_ignore_ascii_case(requested_variant.unwrap_or("")))
                .unwrap_or(true));
    if ready && !wants_variant_switch {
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

    let runtime_dir = managed_engine_runtime_dir(&canonical);
    let is_macos = std::env::consts::OS == "macos";
    let (steps, auto_cmd): (Vec<String>, Option<(&str, Vec<&str>)>) = match canonical.as_str() {
        "llama.cpp" => (
            vec![
                format!(
                    "Download official llama.cpp release ({LLAMA_CPP_RELEASE_TAG}) into {}",
                    runtime_dir.display()
                ),
                "Verify installation: llama-server --version".to_string(),
            ],
            None,
        ),
        "ollama" => {
            if is_macos {
                (
                    vec![
                        "Install Ollama via Homebrew: brew install ollama".to_string(),
                        "Start daemon: ollama serve".to_string(),
                    ],
                    Some(("brew", vec!["install", "ollama"])),
                )
            } else {
                (
                    vec![
                        "Install Ollama: curl -fsSL https://ollama.com/install.sh | sh".to_string(),
                        "Start daemon: ollama serve".to_string(),
                    ],
                    None,
                )
            }
        }
        "vllm" => (
            vec![
                format!(
                    "Install vLLM into isolated venv: {}",
                    runtime_dir.join("venv").display()
                ),
                "Verify installation: vllm --help".to_string(),
            ],
            None,
        ),
        "mlx" => (
            vec![
                format!(
                    "Install MLX-LM into isolated venv: {}",
                    runtime_dir.join("venv").display()
                ),
                "Verify installation: mlx_lm.server --help".to_string(),
            ],
            None,
        ),
        "lmstudio" => (
            vec![
                "Download LM Studio from https://lmstudio.ai/download".to_string(),
                "Install `lms` CLI or start LM Studio Local Server on http://127.0.0.1:1234/v1"
                    .to_string(),
            ],
            None,
        ),
        _ => (
            vec!["Unsupported local engine; choose llama.cpp, ollama, vllm, mlx, or lmstudio."
                .to_string()],
            None,
        ),
    };

    if opt_in_install {
        if canonical == "llama.cpp" {
            match install_managed_llama_cpp_runtime_variant(requested_variant) {
                Ok((bin_path, installed_var)) => {
                    let post = probe_engine_status(&canonical);
                    let post_ready =
                        post.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
                    return json!({
                        "engine": canonical,
                        "ready": post_ready,
                        "installed": post_ready,
                        "attemptedInstall": true,
                        "variant": installed_var.id,
                        "binaryPath": bin_path.display().to_string(),
                        "runtimeDir": runtime_dir.display().to_string(),
                        "status": post,
                        "steps": steps,
                        "message": post.get("message").and_then(|v| v.as_str()).unwrap_or("llama.cpp runtime installed")
                    });
                }
                Err(e) => {
                    return json!({
                        "engine": canonical,
                        "ready": false,
                        "installed": false,
                        "attemptedInstall": true,
                        "error": e,
                        "status": probed,
                        "steps": steps,
                        "message": format!("Managed llama.cpp runtime install failed: {e}")
                    });
                }
            }
        }
        if matches!(canonical.as_str(), "vllm" | "mlx") {
            let pkg = if canonical == "vllm" { "vllm" } else { "mlx-lm" };
            match install_managed_python_venv_engine(&canonical, pkg) {
                Ok((cmd_str, out)) => {
                    let post = probe_engine_status(&canonical);
                    let post_ready =
                        post.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
                    return json!({
                        "engine": canonical,
                        "ready": post_ready,
                        "installed": post_ready,
                        "attemptedInstall": true,
                        "command": cmd_str,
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
                        "error": e,
                        "status": probed,
                        "steps": steps,
                        "message": format!("Managed {canonical} runtime install failed: {e}")
                    });
                }
            }
        }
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
    let cleaned: String = raw
        .replace('/', "-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    cleaned.trim_matches('-').to_string()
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
                let skip_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|name| matches!(name, ".git" | "node_modules"));
                if skip_name {
                    continue;
                }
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
    let cur = reject_symlink_components(src_dir, rel, |_| {
        format!("unsafe plugin entry_path '{entry_rel}': symlink component rejected")
    })?;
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

fn is_git_http_url(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn clone_git_plugin_source(
    store: &Store,
    workspace_root: &Path,
    url_str: &str,
) -> Result<(PathBuf, String), String> {
    if url_str.starts_with('-') {
        return Err("invalid plugin URL: must not start with '-'".into());
    }
    let parsed = Url::parse(url_str).map_err(|e| format!("invalid plugin URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "unsupported plugin URL scheme '{}': only http:// and https:// are allowed",
            parsed.scheme()
        ));
    }
    // Block loopback, private RFC1918, link-local, and cloud metadata SSRF targets.
    nola_tools::web::resolve_and_validate_public_url(url_str)
        .map_err(|e| format!("plugin URL blocked by SSRF guard: {e}"))?;

    let repo_hint = parsed
        .path_segments()
        .and_then(|segs| segs.filter(|s| !s.is_empty()).next_back())
        .map(|s| s.strip_suffix(".git").unwrap_or(s))
        .map(sanitize_plugin_dir_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "git-plugin".to_string());

    let git_bin = find_binary_on_path("git")
        .ok_or_else(|| "git is not installed on PATH; install git to clone plugin repositories".to_string())?;

    let staging_base = store
        .database_path()
        .ok()
        .flatten()
        .map(|p| p.with_extension("plugins").join("staged"))
        .unwrap_or_else(|| workspace_root.join(".nola/plugins/.staged"));
    fs::create_dir_all(&staging_base)
        .map_err(|e| format!("failed to create plugin staging root: {e}"))?;
    let clone_dir = staging_base.join(format!("_clone_{}_{}", repo_hint, new_id()));

    let output = Command::new(git_bin)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--depth", "1", "--", url_str])
        .arg(&clone_dir)
        .output()
        .map_err(|e| format!("failed to invoke git clone: {e}"))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&clone_dir);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("git clone failed ({}): {stderr}", output.status));
    }
    Ok((clone_dir, repo_hint))
}

fn install_staged_plugin_dir(
    store: &Store,
    workspace_root: &Path,
    rt: &str,
    prof: &str,
    src_dir: &Path,
    explicit_manifest_path: Option<&Path>,
    origin_source: Option<&str>,
    fallback_id: Option<&str>,
) -> Result<PluginRecord, String> {
    let nola_manifest_path = explicit_manifest_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| src_dir.join("nola-plugin.json"));
    let pkg_manifest_path = src_dir.join("package.json");

    let nola_manifest: Option<Value> = if nola_manifest_path.is_file() {
        let raw = fs::read_to_string(&nola_manifest_path).map_err(|e| {
            format!(
                "local plugin missing readable nola-plugin.json at '{}': {e}",
                nola_manifest_path.display()
            )
        })?;
        Some(
            serde_json::from_str(&raw)
                .map_err(|e| format!("invalid nola-plugin.json: {e}"))?,
        )
    } else {
        None
    };

    let pkg_manifest: Option<Value> = if pkg_manifest_path.is_file() {
        let raw = fs::read_to_string(&pkg_manifest_path).map_err(|e| {
            format!(
                "plugin missing readable package.json at '{}': {e}",
                pkg_manifest_path.display()
            )
        })?;
        Some(
            serde_json::from_str(&raw)
                .map_err(|e| format!("invalid package.json: {e}"))?,
        )
    } else {
        None
    };

    if nola_manifest.is_none() && pkg_manifest.is_none() {
        return Err(format!(
            "plugin directory '{}' must contain nola-plugin.json or package.json",
            src_dir.display()
        ));
    }

    let primary_manifest = nola_manifest
        .as_ref()
        .or(pkg_manifest.as_ref())
        .expect("checked above");

    let raw_id = nola_manifest
        .as_ref()
        .and_then(|m| m.get("id").or_else(|| m.get("name")).and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            pkg_manifest
                .as_ref()
                .and_then(|m| m.get("name").and_then(Value::as_str))
                .filter(|s| !s.trim().is_empty())
        })
        .or(fallback_id)
        .or_else(|| src_dir.file_name().and_then(|s| s.to_str()))
        .unwrap_or("plugin");
    let safe_name = sanitize_plugin_dir_name(raw_id);
    if safe_name.is_empty() {
        return Err("could not derive valid plugin directory name".into());
    }

    if let Some(existing) = store
        .get_module_record::<PluginRecord>(KIND_PLUGIN, &safe_name)
        .map_err(|e| e.to_string())?
    {
        if existing.capabilities.iter().any(|cap| {
            cap.strip_prefix("runtime:").is_some_and(|old| old != rt)
                || cap.strip_prefix("profile:").is_some_and(|old| old != prof)
        }) {
            return Err("plugin identifier belongs to another profile".into());
        }
    }

    // Verify optional entry file path safety & SHA-256 digest declared in nola-plugin.json before staging
    let entry_rel = nola_manifest
        .as_ref()
        .and_then(|m| m.get("entry_path").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    let validated_entry_rel = if !entry_rel.is_empty() {
        Some(validate_plugin_entry_rel(src_dir, &entry_rel)?)
    } else {
        None
    };
    if let Some(expected_sha) = nola_manifest
        .as_ref()
        .and_then(|m| m.get("sha256").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let target_to_hash = if let Some(ref rel) = validated_entry_rel {
            src_dir.join(rel)
        } else {
            nola_manifest_path.clone()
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
    if let Some(ref manifest) = nola_manifest {
        collect_plugin_tools(manifest, &safe_name, src_dir, &mut tools);
        if !tools.errors.is_empty() {
            return Err(tools.errors.join(", "));
        }
    }
    let skill_dirs = tools
        .skill_dirs
        .iter()
        .map(|dir| {
            dir.strip_prefix(src_dir)
                .map(|relative| dest_dir.join(relative))
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (_file_count, bundle_sha) = stage_plugin_directory(src_dir, &dest_dir)?;

    let name = nola_manifest
        .as_ref()
        .and_then(|m| m.get("name").and_then(Value::as_str))
        .or_else(|| {
            pkg_manifest
                .as_ref()
                .and_then(|m| {
                    m.get("dsh")
                        .and_then(|d| d.get("displayName"))
                        .or_else(|| m.get("displayName"))
                        .or_else(|| m.get("name"))
                        .and_then(Value::as_str)
                })
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&safe_name)
        .to_string();
    let version = primary_manifest
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("0.1.0")
        .to_string();
    let mut capabilities: Vec<String> = nola_manifest
        .as_ref()
        .and_then(|m| m.get("capabilities").and_then(Value::as_array))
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
    if let Some(orig) = origin_source {
        if !orig.trim().is_empty() {
            capabilities.push(format!("source:{orig}"));
        }
    }

    // If this is a pure package.json DSH package (no nola-plugin.json), invoke `dsh` when present;
    // when `dsh` CLI is not installed on PATH, still register cleanly with `dsh_cli_available:false`.
    if nola_manifest.is_none() && pkg_manifest.is_some() && rt == "dsh" {
        let pkg_name = pkg_manifest
            .as_ref()
            .and_then(|m| m.get("name").and_then(Value::as_str))
            .filter(|n| !n.is_empty() && !n.starts_with('-'))
            .unwrap_or(&safe_name);
        capabilities.push(format!("harness_remove:{pkg_name}"));
        if find_binary_on_path("dsh").is_some() {
            let install_arg = origin_source
                .filter(|s| is_git_http_url(s))
                .map(ToString::to_string)
                .unwrap_or_else(|| dest_dir.to_string_lossy().into_owned());
            if run_harness_package_manager(store, rt, prof, true, &install_arg).is_ok() {
                capabilities.push("harness_registered:true".to_string());
            }
        } else {
            capabilities.push("dsh_cli_available:false".to_string());
        }
    }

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
    let entry_path = if !entry_rel.is_empty() {
        dest_dir.join(&entry_rel).display().to_string()
    } else if nola_manifest.is_some() {
        dest_dir.join("nola-plugin.json").display().to_string()
    } else {
        dest_dir.join("package.json").display().to_string()
    };
    let rec = PluginRecord {
        id: safe_name,
        name,
        version,
        entry_path,
        enabled: nola_manifest
            .as_ref()
            .and_then(|m| m.get("enabled").and_then(Value::as_bool))
            .unwrap_or(true),
        capabilities,
    };
    store
        .with_write_tx(|tx| {
            tx.put_module_record(KIND_PLUGIN_TOOLS, &rec.id, &installed_tools)?;
            tx.put_module_record(KIND_PLUGIN, &rec.id, &rec)
        })
        .map_err(|e| e.to_string())?;
    Ok(rec)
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

    // 1. Handle URL sources (only http:// and https:// allowed; SSRF-checked; shallow git clone)
    if src_trimmed.contains("://") {
        let (cloned_dir, repo_hint) = clone_git_plugin_source(store, workspace_root, src_trimmed)?;
        let res = install_staged_plugin_dir(
            store,
            workspace_root,
            rt,
            prof,
            &cloned_dir,
            None,
            Some(src_trimmed),
            Some(&repo_hint),
        );
        let _ = fs::remove_dir_all(&cloned_dir);
        return res;
    }

    // 2. Handle local file or directory (nola-plugin.json OR package.json)
    let src_path = Path::new(src_trimmed);
    if src_path.exists() {
        if src_path.is_file() {
            let parent = src_path
                .parent()
                .ok_or_else(|| "plugin manifest has no parent directory".to_string())?;
            return install_staged_plugin_dir(
                store,
                workspace_root,
                rt,
                prof,
                parent,
                Some(src_path),
                Some(src_trimmed),
                None,
            );
        }
        if src_path.is_dir() {
            return install_staged_plugin_dir(
                store,
                workspace_root,
                rt,
                prof,
                src_path,
                None,
                Some(src_trimmed),
                None,
            );
        }
    }

    // 3. Reject CLI flag injection (e.g. `--...` / `-...`) before invoking `pi`/`dsh`
    if src_trimmed.starts_with('-') {
        return Err(format!(
            "invalid plugin source '{src_trimmed}': package source must not start with '-'"
        ));
    }

    let capabilities = vec![format!("runtime:{rt}"), format!("profile:{prof}"), "harness_registered:true".into()];
    run_harness_package_manager(store, rt, prof, true, src_trimmed)?;
    let id = format!("harness:{rt}:{prof}:{src_trimmed}");
    let rec = PluginRecord {
        id: id.clone(),
        name: src_trimmed.to_owned(),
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
        let harness_registered = record.entry_path.is_empty()
            || record.capabilities.iter().any(|c| c == "harness_registered:true");
        if harness_registered {
            if let (Some(runtime), Some(profile)) = (scope("runtime:"), scope("profile:")) {
                if find_binary_on_path(runtime).is_some() || record.entry_path.is_empty() {
                    run_harness_package_manager(
                        &suite.store,
                        runtime,
                        profile,
                        false,
                        scope("harness_remove:").unwrap_or(&record.name),
                    )
                    .map_err(nola_store::StoreError::Other)?;
                }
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
    // Clean up isolated plugin storage and sidebar preferences on uninstall.
    let storage_kind = plugin_storage_kind(id);
    let _ = suite.store.with_write_tx(|tx| {
        for k in tx.list_module_record_ids(&storage_kind)? {
            tx.delete_module_record(&storage_kind, &k)?;
        }
        Ok(())
    });
    let _ = cleanup_plugin_sidebar_prefs(&suite.store, id);
    let _ = suite.store.delete_module_record(KIND_PLUGIN_TOOLS, id);
    suite.delete_record(KIND_PLUGIN, id)
}

/// Normalize the editor and manifest encodings once, then let the typed
/// transport schema validate arguments, headers, environment and OAuth options.
pub fn parse_mcp_fields(
    mut fields: serde_json::Map<String, Value>, id: String, name: String,
) -> Result<nola_store::db::McpRecord, String> {
    #[derive(Deserialize)]
    struct Entry {
        #[serde(flatten)]
        config: McpServerConfig,
        #[serde(flatten)]
        extras: serde_json::Map<String, Value>,
    }
    fields.insert("id".into(), json!(id));
    fields.insert("name".into(), json!(name));
    fields.entry("enabled").or_insert(json!(true));
    if let Some(endpoint) = fields.remove("endpoint") {
        fields.entry("url").or_insert(endpoint);
    }
    if let Some(Value::Array(argv)) = fields.get("command") {
        let Some((command, args)) = argv.split_first() else {
            return Err("empty MCP command".into());
        };
        let mut args = args.to_vec();
        if let Some(explicit) = fields.get("args") {
            args.extend_from_slice(explicit.as_array().ok_or("invalid MCP arguments")?);
        }
        fields.insert("command".into(), command.clone());
        fields.insert("args".into(), Value::Array(args));
    }
    let has_command = fields.get("command").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    let transport = match fields.get("transport").and_then(Value::as_str)
        .unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "" if has_command => "stdio",
        "stdio" => "stdio",
        "" | "http" | "streamable_http" | "streamable-http" => "streamable_http",
        "sse" | "server_sent_events" | "server-sent-events" => "server_sent_events",
        _ => return Err("unsupported MCP transport".into()),
    };
    fields.insert("transport".into(), json!(transport));
    let entry: Entry = serde_json::from_value(Value::Object(fields)).map_err(|_| "invalid MCP configuration")?;
    let mut row = nola_store::db::McpRecord::new(entry.config);
    row.extras = entry.extras;
    Ok(row)
}

fn parse_plugin_mcp_server(plugin_id: &str, raw: &Value) -> Result<McpServerConfig, String> {
    let a = Args(raw);
    let name = a.str_any_trimmed(&["name", "id"])
        .ok_or_else(|| format!("plugin '{plugin_id}' MCP entry missing name/id"))?;
    let id = a.str_trimmed("id").map(str::to_owned).unwrap_or_else(|| format!("plugin:{plugin_id}:{name}"));
    Ok(parse_mcp_fields(raw.as_object().ok_or("invalid MCP entry")?.clone(), id, name.to_owned())?.config)
}

fn collect_plugin_tools(manifest: &Value, id: &str, dir: &Path, summary: &mut PluginRuntimeSummary) {
    let mut push_mcp = |entry: &Value| match parse_plugin_mcp_server(id, entry) {
        Ok(cfg) if cfg.enabled => summary.mcp_servers.push(cfg),
        Ok(_) => {}
        Err(e) => summary.errors.push(e),
    };
    if let Some(mcp_val) = manifest.get("mcp_servers").or_else(|| manifest.get("mcpServers")) {
        match mcp_val {
            Value::Array(arr) => arr.iter().for_each(&mut push_mcp),
            Value::Object(map) => {
                for (key, val) in map {
                    let mut merged = val.clone();
                    if let Some(obj) = merged.as_object_mut() {
                        obj.entry("name").or_insert_with(|| json!(key));
                    }
                    push_mcp(&merged);
                }
            }
            _ => {}
        }
    }

    let mut declared_skill_paths = if manifest.get("skill_dirs").is_some() {
        Args(manifest).str_list("skill_dirs")
    } else {
        Args(manifest).str_list("skills")
    };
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
    Ok(effective_mcp_records(store, workspace)?.into_iter().map(|r| r.config).collect())
}

pub fn plugin_mcp_servers(store: &Store, workspace: &Path) -> Result<impl Iterator<Item=McpServerConfig>, nola_store::StoreError> {
    Ok(active_plugin_tools(store, workspace)?.into_iter().flat_map(|p| p.servers))
}

pub fn effective_mcp_records(store: &Store, workspace: &Path) -> Result<Vec<nola_store::db::McpRecord>, nola_store::StoreError> {
    let mut records = store.mcp_records()?;
    for server in plugin_mcp_servers(store, workspace)? {
        if !records.iter().any(|r| r.config.id == server.id) {
            let mut record = nola_store::db::McpRecord::new(server);
            record.created_at_ms = 0;
            record.revision = 1;
            records.push(record);
        }
    }
    Ok(records)
}

pub(crate) fn installed_skill_dirs(store: &Store, workspace: &Path) -> Vec<PathBuf> {
    active_plugin_tools(store, workspace).unwrap_or_default().into_iter()
        .flat_map(|plugin| plugin.skill_dirs)
        .collect()
}

fn plugin_manifest_id(manifest: &Value, folder_name: &str) -> String {
    Args(manifest)
        .str_trimmed("id")
        .unwrap_or(folder_name)
        .to_string()
}

fn plugin_enabled_state(records: &[PluginRecord], id: &str, folder: &str, manifest: &Value) -> bool {
    records
        .iter()
        .find(|r| r.id == id || r.id == folder)
        .map(|r| r.enabled)
        .or_else(|| manifest.get("enabled").and_then(Value::as_bool))
        .unwrap_or(true)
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

    let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) else {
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
                summary.errors.push(format!("failed to parse {}: {e}", manifest_path.display()));
                continue;
            }
        };
        let folder_name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("plugin").to_string();
        let id = plugin_manifest_id(&manifest, &folder_name);
        let enabled = stored
            .get(&id)
            .map(|r| r.enabled)
            .unwrap_or_else(|| Args(&manifest).bool("enabled", true));
        if !enabled {
            continue;
        }

        let m = Args(&manifest);
        summary.enabled_plugins.push(json!({
            "id": id,
            "name": m.str_or("name", &id),
            "version": m.str_or("version", "0.1.0"),
            "directory": dir.display().to_string()
        }));
        collect_plugin_tools(&manifest, &id, &dir, &mut summary);
        summary.pages.extend(plugin_page_documents(&dir, &folder_name, &id, &manifest));
    }

    summary
}

fn read_json_file(path: &Path) -> Option<Value> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

fn is_dsh_cordis_package(pkg: &Value) -> bool {
    if pkg
        .get("exports")
        .and_then(|e| e.get("./client"))
        .is_some()
    {
        return true;
    }
    if pkg
        .get("dsh")
        .and_then(|d| d.get("client"))
        .is_some()
    {
        return true;
    }
    if pkg.get("cordis").is_some() {
        return true;
    }
    for dep_key in ["dependencies", "peerDependencies", "devDependencies"] {
        if let Some(deps) = pkg.get(dep_key).and_then(Value::as_object) {
            if deps
                .keys()
                .any(|k| k.starts_with("@deepseek-ai/") || k == "cordis")
            {
                return true;
            }
        }
    }
    false
}

fn normalize_render_mode(raw: Option<&str>, has_url: bool) -> &'static str {
    match raw.map(str::trim).unwrap_or("") {
        "html" => "html",
        "a2ui" => "a2ui",
        "dsh_cordis" => "dsh_cordis",
        "local_service" => "local_service",
        _ if has_url => "local_service",
        _ => "html",
    }
}

fn make_full_page_id(plugin_id: &str, raw_page_id: &str) -> String {
    if raw_page_id.contains(':') {
        raw_page_id.to_string()
    } else {
        format!("{plugin_id}:{raw_page_id}")
    }
}

fn build_page_descriptor(
    plugin_id: &str,
    pkg_name: &str,
    item: &Value,
    default_order: i64,
    default_render_mode: Option<&str>,
    dsh_cli_available: bool,
) -> Option<Value> {
    let raw_page_id = item
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let full_id = make_full_page_id(plugin_id, raw_page_id);
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_page_id);
    let mut title_i18n = item["title_i18n"].as_object().cloned().unwrap_or_default();
    title_i18n.retain(|_, value| value.as_str().is_some_and(|text| !text.trim().is_empty()));
    let icon = item
        .get("icon")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("puzzlepiece.extension");
    let has_url = item
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let render_mode = normalize_render_mode(
        item.get("render_mode")
            .and_then(Value::as_str)
            .or(default_render_mode),
        has_url,
    );
    let entry = item
        .get("entry")
        .or_else(|| item.get("html_path"))
        .or_else(|| item.get("file"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let url = item.get("url").and_then(Value::as_str).unwrap_or("");
    let sidebar_obj = item.get("sidebar");
    let default_pinned = sidebar_obj
        .and_then(|s| s.get("default_pinned"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let order = sidebar_obj
        .and_then(|s| s.get("order"))
        .and_then(Value::as_i64)
        .unwrap_or(default_order);
    let keep_alive = item
        .get("keep_alive")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let permissions = item["permissions"].as_array()
        .map(|values| values.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["storage.plugin"]);
    let package = item
        .get("package")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(pkg_name);

    Some(json!({
        "id": full_id,
        "page_id": raw_page_id,
        "plugin_id": plugin_id,
        "package": package,
        "title": title,
        "title_i18n": title_i18n,
        "icon": icon,
        "render_mode": render_mode,
        "entry": entry,
        "url": url,
        "sidebar": {
            "default_pinned": default_pinned,
            "pinned": default_pinned,
            "order": order
        },
        "keep_alive": keep_alive,
        "permissions": permissions,
        "dsh_cli_available": dsh_cli_available
    }))
}

fn discover_plugin_pages_in_dir(
    dir: &Path,
    pkg_name: &str,
    plugin_id: &str,
    nola_manifest: Option<&Value>,
    pkg_manifest: Option<&Value>,
    dsh_cli_available: bool,
) -> Vec<Value> {
    // Priority 1: explicit `nola-plugin.json` `pages` OR `package.json` `nola.pages`
    let p1_raw: Vec<Value> = nola_manifest
        .and_then(|m| m.get("pages").and_then(Value::as_array))
        .or_else(|| {
            pkg_manifest
                .and_then(|p| p.get("nola"))
                .and_then(|n| n.get("pages"))
                .and_then(Value::as_array)
        })
        .cloned()
        .unwrap_or_default();
    if !p1_raw.is_empty() {
        return p1_raw
            .iter()
            .filter_map(|item| {
                build_page_descriptor(plugin_id, pkg_name, item, 50, Some("html"), dsh_cli_available)
            })
            .collect();
    }

    // Priority 2: DeepSeek Harness (`dsh_cordis`) auto-discovery from `package.json`
    if let Some(pkg) = pkg_manifest {
        if is_dsh_cordis_package(pkg) {
            let pkg_display_name = pkg
                .get("dsh")
                .and_then(|d| d.get("displayName"))
                .or_else(|| pkg.get("displayName"))
                .or_else(|| pkg.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(plugin_id);
            let title_i18n = pkg
                .get("dsh")
                .and_then(|d| d.get("title_i18n"))
                .or_else(|| pkg.get("title_i18n"))
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let icon = pkg
                .get("dsh")
                .and_then(|d| d.get("icon"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("puzzlepiece.extension");
            let client_entry = pkg
                .get("dsh")
                .and_then(|d| d.get("client"))
                .and_then(Value::as_str)
                .or_else(|| {
                    pkg.get("exports")
                        .and_then(|e| e.get("./client"))
                        .and_then(|c| {
                            c.as_str().or_else(|| {
                                c.get("import")
                                    .or_else(|| c.get("default"))
                                    .and_then(Value::as_str)
                            })
                        })
                })
                .unwrap_or("");
            let real_pkg_name = pkg
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(pkg_name);
            return vec![json!({
                "id": format!("{plugin_id}:main"),
                "page_id": "main",
                "plugin_id": plugin_id,
                "package": real_pkg_name,
                "title": pkg_display_name,
                "title_i18n": title_i18n,
                "icon": icon,
                "render_mode": "dsh_cordis",
                "entry": client_entry,
                "url": "",
                "sidebar": {
                    "default_pinned": true,
                    "pinned": true,
                    "order": 50
                },
                "keep_alive": true,
                "permissions": ["storage.plugin", "chat.send"],
                "dsh_cli_available": dsh_cli_available
            })];
        }
    }

    // Priority 3: `web-pages.json` / `pages.json` -> `local_service` (or explicit render_mode)
    for filename in ["web-pages.json", "pages.json"] {
        if let Some(parsed) = read_json_file(&dir.join(filename)) {
            let arr: Vec<Value> = match parsed {
                Value::Array(a) => a,
                Value::Object(map) => map
                    .get("pages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            if !arr.is_empty() {
                let default_mode = if filename == "web-pages.json" {
                    Some("local_service")
                } else {
                    None
                };
                return arr
                    .iter()
                    .filter_map(|item| {
                        build_page_descriptor(
                            plugin_id,
                            pkg_name,
                            item,
                            60,
                            default_mode,
                            dsh_cli_available,
                        )
                    })
                    .collect();
            }
        }
    }

    Vec::new()
}

fn read_safe_regular_plugin_file(dir: &Path, rel_path: &str) -> Result<String, String> {
    let rel = validate_plugin_entry_rel(dir, rel_path)?;
    let candidate = dir.join(&rel);
    let meta = fs::symlink_metadata(&candidate)
        .map_err(|e| format!("plugin file '{}' unreadable: {e}", rel_path))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!("plugin file '{}' must be a regular file", rel_path));
    }
    if meta.len() > MAX_PLUGIN_HTML_BYTES as u64 {
        return Err(format!(
            "plugin file '{}' exceeds {} byte limit",
            rel_path, MAX_PLUGIN_HTML_BYTES
        ));
    }
    fs::read_to_string(&candidate)
        .map_err(|e| format!("failed reading plugin file '{}': {e}", rel_path))
}

fn resolve_plugin_dir_for_id(
    store: &Store,
    workspace_root: &Path,
    plugin_id: &str,
) -> Option<PathBuf> {
    if let Ok(Some(rec)) = store.get_module_record::<PluginRecord>(KIND_PLUGIN, plugin_id) {
        if !rec.entry_path.trim().is_empty() {
            let ep = PathBuf::from(&rec.entry_path);
            if ep.is_dir() {
                return Some(ep);
            }
            if let Some(parent) = ep.parent() {
                if parent.is_dir() {
                    return Some(parent.to_path_buf());
                }
            }
        }
    }
    let ws_candidate = workspace_root.join(".nola/plugins").join(plugin_id);
    if ws_candidate.is_dir() {
        return Some(ws_candidate);
    }
    if let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let folder = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("plugin");
            let nola_manifest = read_json_file(&dir.join("nola-plugin.json"));
            let id = nola_manifest
                .as_ref()
                .map(|m| plugin_manifest_id(m, folder))
                .unwrap_or_else(|| folder.to_string());
            if id == plugin_id {
                return Some(dir);
            }
        }
    }
    None
}

fn collect_all_plugin_dirs(
    store: &Store,
    workspace_root: &Path,
    records: &[PluginRecord],
) -> Vec<(String, String, PathBuf, Option<Value>, Option<Value>)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();

    if let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let Some(folder) = dir.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            if folder.starts_with('.') {
                continue;
            }
            let nola_manifest = read_json_file(&dir.join("nola-plugin.json"));
            let pkg_manifest = read_json_file(&dir.join("package.json"));
            if nola_manifest.is_none() && pkg_manifest.is_none() && !dir.join("pages.json").is_file() && !dir.join("web-pages.json").is_file() {
                continue;
            }
            let id = nola_manifest
                .as_ref()
                .map(|m| plugin_manifest_id(m, &folder))
                .unwrap_or_else(|| folder.clone());
            if seen.insert(id.clone()) {
                out.push((id, folder, dir, nola_manifest, pkg_manifest));
            }
        }
    }

    for rec in records {
        if seen.contains(&rec.id) || rec.entry_path.trim().is_empty() {
            continue;
        }
        let ep = PathBuf::from(&rec.entry_path);
        let dir = if ep.is_dir() {
            ep
        } else if let Some(parent) = ep.parent() {
            parent.to_path_buf()
        } else {
            continue;
        };
        if !dir.is_dir() {
            continue;
        }
        let folder = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&rec.id)
            .to_string();
        let nola_manifest = read_json_file(&dir.join("nola-plugin.json"));
        let pkg_manifest = read_json_file(&dir.join("package.json"));
        if seen.insert(rec.id.clone()) {
            out.push((rec.id.clone(), folder, dir, nola_manifest, pkg_manifest));
        }
    }

    // Also inspect `<db-stem>.plugins/staged/*` if present.
    if let Ok(Some(db_path)) = store.database_path() {
        let staged_root = db_path.with_extension("plugins").join("staged");
        if let Ok(entries) = fs::read_dir(&staged_root) {
            for entry in entries.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let Some(folder) = dir.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
                    continue;
                };
                if folder.starts_with("_clone_") || folder.starts_with('.') {
                    continue;
                }
                let nola_manifest = read_json_file(&dir.join("nola-plugin.json"));
                let pkg_manifest = read_json_file(&dir.join("package.json"));
                let id = nola_manifest
                    .as_ref()
                    .map(|m| plugin_manifest_id(m, &folder))
                    .unwrap_or_else(|| folder.clone());
                if seen.insert(id.clone()) {
                    out.push((id, folder, dir, nola_manifest, pkg_manifest));
                }
            }
        }
    }

    out
}

fn plugin_storage_kind(plugin_id: &str) -> String {
    format!("plugin_storage:{}", plugin_id.trim())
}

fn validate_plugin_storage_args(plugin_id: &str, key: &str) -> Result<(String, String), String> {
    let pid = plugin_id.trim();
    if pid.is_empty() || pid.len() > 128 || pid.contains("..") || pid.contains('\0') {
        return Err("invalid plugin_id for plugin storage".into());
    }
    let k = key.trim();
    if k.is_empty() || k.len() > 256 || k.contains('\0') {
        return Err("invalid key for plugin storage".into());
    }
    Ok((plugin_storage_kind(pid), k.to_string()))
}

pub fn plugin_storage_get(store: &Store, plugin_id: &str, key: &str) -> Result<Option<Value>, String> {
    let (kind, k) = validate_plugin_storage_args(plugin_id, key)?;
    store
        .get_module_record::<Value>(&kind, &k)
        .map_err(|e| e.to_string())
}

pub fn plugin_storage_set(
    store: &Store,
    plugin_id: &str,
    key: &str,
    value: Value,
) -> Result<Value, String> {
    let (kind, k) = validate_plugin_storage_args(plugin_id, key)?;
    store
        .put_module_record(&kind, &k, &value)
        .map_err(|e| e.to_string())?;
    Ok(value)
}

pub fn plugin_storage_delete(store: &Store, plugin_id: &str, key: &str) -> Result<bool, String> {
    let (kind, k) = validate_plugin_storage_args(plugin_id, key)?;
    store
        .delete_module_record(&kind, &k)
        .map_err(|e| e.to_string())
}

fn cleanup_plugin_sidebar_prefs(store: &Store, plugin_id: &str) -> Result<(), String> {
    let prefix = format!("{plugin_id}:");
    let Some(mut prefs) = store
        .get_kv(KV_PLUGIN_SIDEBAR_PREFS)
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    if let Some(map) = prefs.as_object_mut() {
        let before = map.len();
        map.retain(|k, _| k != plugin_id && !k.starts_with(&prefix));
        if map.len() != before {
            store
                .set_kv(KV_PLUGIN_SIDEBAR_PREFS, &prefs)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Update persisted sidebar pin / order preference for a plugin page in KV `plugin_sidebar_prefs`.
pub fn patch_plugin_page_sidebar(
    store: &Store,
    full_page_id: &str,
    pinned: Option<bool>,
    order: Option<i64>,
) -> Result<Value, String> {
    let pid = full_page_id.trim();
    if pid.is_empty() {
        return Err("full_page_id must not be empty".into());
    }
    let mut prefs = store
        .get_kv(KV_PLUGIN_SIDEBAR_PREFS)
        .map_err(|e| e.to_string())?
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    let entry = prefs
        .as_object_mut()
        .expect("object")
        .entry(pid.to_string())
        .or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    if let Some(p) = pinned {
        entry["pinned"] = json!(p);
    }
    if let Some(o) = order {
        entry["order"] = json!(o);
    }
    let updated_entry = entry.clone();
    store
        .set_kv(KV_PLUGIN_SIDEBAR_PREFS, &prefs)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "id": pid,
        "pinned": updated_entry.get("pinned").and_then(Value::as_bool),
        "order": updated_entry.get("order").and_then(Value::as_i64)
    }))
}

/// List all enabled interactive plugin pages across Priority 1 (`nola-plugin.json` / `package.json`
/// `nola.pages`), Priority 2 (`dsh_cordis`), and Priority 3 (`web-pages.json` / `pages.json`),
/// merged with KV `plugin_sidebar_prefs` and `dsh_cli_available`.
pub fn list_plugin_pages(store: &Store, workspace_root: &Path) -> Vec<Value> {
    let dsh_cli_available = find_binary_on_path("dsh").is_some();
    let records = store
        .list_module_records::<PluginRecord>(KIND_PLUGIN)
        .unwrap_or_default();
    let prefs = store
        .get_kv(KV_PLUGIN_SIDEBAR_PREFS)
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));

    let mut pages = Vec::new();
    for (plugin_id, folder, dir, nola_manifest, pkg_manifest) in
        collect_all_plugin_dirs(store, workspace_root, &records)
    {
        let fallback_manifest = Value::Null;
        let enabled_manifest = nola_manifest.as_ref().unwrap_or(&fallback_manifest);
        if !plugin_enabled_state(&records, &plugin_id, &folder, enabled_manifest) {
            continue;
        }
        pages.extend(discover_plugin_pages_in_dir(
            &dir,
            &folder,
            &plugin_id,
            nola_manifest.as_ref(),
            pkg_manifest.as_ref(),
            dsh_cli_available,
        ));
    }

    // Priority 3 global DSH web-pages registry (`<db-stem>.plugins/harness/dsh/web-pages.json`)
    if let Ok(Some(db_path)) = store.database_path() {
        let global_web_pages = db_path
            .with_extension("plugins")
            .join("harness")
            .join("dsh")
            .join("web-pages.json");
        if let Some(parsed) = read_json_file(&global_web_pages) {
            let arr: Vec<Value> = match parsed {
                Value::Array(a) => a,
                Value::Object(map) => map
                    .get("pages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for item in arr {
                let pid = item
                    .get("plugin_id")
                    .or_else(|| item.get("package"))
                    .and_then(Value::as_str)
                    .unwrap_or("dsh");
                if let Some(desc) = build_page_descriptor(
                    pid,
                    pid,
                    &item,
                    60,
                    Some("local_service"),
                    dsh_cli_available,
                ) {
                    pages.push(desc);
                }
            }
        }
    }

    // Keep the first source in discovery order, including for document reads.
    let mut seen = std::collections::BTreeSet::new();
    pages.retain(|page| seen.insert(page["id"].as_str().unwrap_or_default().to_owned()));
    // Merge sidebar pin/order overrides from KV `plugin_sidebar_prefs`
    if let Some(prefs_map) = prefs.as_object() {
        for page in &mut pages {
            let full_id = page
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(override_obj) = prefs_map.get(&full_id).and_then(Value::as_object) {
                if let Some(sidebar) = page.get_mut("sidebar").and_then(Value::as_object_mut) {
                    if let Some(pinned) = override_obj.get("pinned").and_then(Value::as_bool) {
                        sidebar.insert("pinned".into(), json!(pinned));
                    }
                    if let Some(order) = override_obj.get("order").and_then(Value::as_i64) {
                        sidebar.insert("order".into(), json!(order));
                    }
                }
            }
        }
    }

    pages.sort_by(|a, b| {
        let oa = a["sidebar"]["order"].as_i64().unwrap_or(50);
        let ob = b["sidebar"]["order"].as_i64().unwrap_or(50);
        let pinned = |page: &Value| page["sidebar"]["pinned"] == true;
        pinned(b).cmp(&pinned(a))
            .then_with(|| oa.cmp(&ob))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    pages
}

/// Read an interactive plugin page document (safe regular HTML/A2UI entry file, or
/// `dsh_cordis` / loopback-validated `local_service` launch descriptor).
pub fn read_plugin_page_document(
    store: &Store,
    workspace_root: &Path,
    full_page_id: &str,
) -> Result<Value, String> {
    let target = full_page_id.trim();
    if target.is_empty() {
        return Err("page id must not be empty".into());
    }
    let pages = list_plugin_pages(store, workspace_root);
    let mut page = pages
        .into_iter()
        .find(|p| p["id"].as_str() == Some(target) || p["page_id"].as_str() == Some(target))
        .ok_or_else(|| format!("plugin_page_not_found: {target}"))?;

    let plugin_id = page["plugin_id"].as_str().unwrap_or("").to_string();
    let render_mode = page["render_mode"].as_str().unwrap_or("html").to_string();
    let entry = page["entry"].as_str().unwrap_or("").to_string();
    let url_str = page["url"].as_str().unwrap_or("").to_string();
    let dsh_cli_available = find_binary_on_path("dsh").is_some();

    match render_mode.as_str() {
        "html" => {
            let dir = resolve_plugin_dir_for_id(store, workspace_root, &plugin_id)
                .ok_or_else(|| format!("plugin directory not found for '{plugin_id}'"))?;
            let nola_manifest = read_json_file(&dir.join("nola-plugin.json"));
            let pkg_manifest = read_json_file(&dir.join("package.json"));
            let page_id_short = page["page_id"].as_str().unwrap_or("");
            let inline_html = nola_manifest
                .as_ref()
                .and_then(|m| m.get("pages").and_then(Value::as_array))
                .or_else(|| {
                    pkg_manifest
                        .as_ref()
                        .and_then(|p| p.get("nola"))
                        .and_then(|n| n.get("pages"))
                        .and_then(Value::as_array)
                })
                .and_then(|arr| {
                    arr.iter().find(|item| {
                        item.get("id").and_then(Value::as_str) == Some(page_id_short)
                            || item.get("id").and_then(Value::as_str) == Some(target)
                    })
                })
                .and_then(|item| item.get("html").and_then(Value::as_str))
                .map(ToString::to_string);

            let html = if let Some(inline) = inline_html {
                if inline.len() > MAX_PLUGIN_HTML_BYTES {
                    return Err("inline plugin html exceeds maximum size limit".into());
                }
                inline
            } else if !entry.is_empty() {
                read_safe_regular_plugin_file(&dir, &entry)?
            } else {
                String::new()
            };
            page["html"] = json!(html);
        }
        "a2ui" => {
            let dir = resolve_plugin_dir_for_id(store, workspace_root, &plugin_id)
                .ok_or_else(|| format!("plugin directory not found for '{plugin_id}'"))?;
            let a2ui_doc = if !entry.is_empty() {
                let raw = read_safe_regular_plugin_file(&dir, &entry)?;
                serde_json::from_str::<Value>(&raw)
                    .map_err(|e| format!("invalid a2ui document '{entry}': {e}"))?
            } else {
                json!({})
            };
            page["a2ui"] = a2ui_doc;
            page["html"] = json!("");
        }
        "dsh_cordis" => {
            page["dsh_cli_available"] = json!(dsh_cli_available);
            page["launch"] = json!({
                "runtime": "dsh",
                "profile": "web",
                "plugin": page["package"].as_str().unwrap_or(&plugin_id),
                "client_entry": entry,
                "install_package": "@deepseek-ai/dsh",
                "ready": dsh_cli_available
            });
            page["html"] = json!("");
        }
        "local_service" => {
            let parsed = Url::parse(&url_str)
                .map_err(|e| format!("invalid local_service url '{url_str}': {e}"))?;
            if !matches!(parsed.scheme(), "http" | "https") || !is_loopback_parsed_url(&parsed) {
                return Err(format!(
                    "local_service url '{url_str}' must be a loopback http(s) address"
                ));
            }
            page["launch"] = json!({
                "runtime": "local_service",
                "url": url_str,
                "ready": true
            });
            page["html"] = json!("");
        }
        other => {
            return Err(format!("unsupported plugin render_mode '{other}'"));
        }
    }

    Ok(page)
}

/// Resolve and read a static asset file inside an installed plugin's root directory,
/// enforcing strict canonical path containment (rejecting `..`, absolute paths,
/// symlinks, non-regular files, and oversized payloads).
pub fn read_plugin_page_asset(
    store: &Store,
    workspace_root: &Path,
    plugin_id: &str,
    page_slug: &str,
    asset_rel: &str,
) -> Result<(Vec<u8>, &'static str), (u16, String)> {
    const MAX_PLUGIN_ASSET_BYTES: u64 = 8 * 1024 * 1024;
    let pid = plugin_id.trim();
    let slug = page_slug.trim();
    let rel_raw = asset_rel.trim();
    if pid.is_empty() || slug.is_empty() || rel_raw.is_empty() {
        return Err((400, "plugin_id, page_slug, and asset path are required".into()));
    }
    if rel_raw.contains('\0') || rel_raw.contains('\\') {
        return Err((400, "invalid plugin asset path".into()));
    }
    let dir = resolve_plugin_dir_for_id(store, workspace_root, pid)
        .ok_or_else(|| (404, format!("plugin_not_found: {pid}")))?;
    let canon_root = fs::canonicalize(&dir)
        .map_err(|e| (404, format!("plugin directory unavailable for '{pid}': {e}")))?;

    let rel = validate_plugin_entry_rel(&canon_root, rel_raw).map_err(|e| (400, e))?;
    let candidate = canon_root.join(&rel);
    let meta = fs::symlink_metadata(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (404, format!("plugin asset '{rel_raw}' not found"))
        } else {
            (400, format!("plugin asset '{rel_raw}' unreadable: {e}"))
        }
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err((
            400,
            format!("plugin asset '{rel_raw}' must be a regular file"),
        ));
    }
    let canon_file = fs::canonicalize(&candidate)
        .map_err(|e| (400, format!("failed to canonicalize plugin asset: {e}")))?;
    if !canon_file.starts_with(&canon_root) {
        return Err((
            403,
            format!("plugin asset '{rel_raw}' escapes plugin root directory"),
        ));
    }
    if meta.len() > MAX_PLUGIN_ASSET_BYTES {
        return Err((
            413,
            format!(
                "plugin asset '{rel_raw}' exceeds {} byte limit",
                MAX_PLUGIN_ASSET_BYTES
            ),
        ));
    }
    let bytes = fs::read(&canon_file)
        .map_err(|e| (500, format!("failed reading plugin asset '{rel_raw}': {e}")))?;
    let ext = canon_file
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let content_type = match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    };
    Ok((bytes, content_type))
}

/// Smoke-test an installed plugin: verify record, staged directory/manifest,
/// safe regular HTML/A2UI entry files, loopback `local_service` URLs, and `dsh` CLI availability.
pub fn test_plugin(store: &Store, workspace_root: &Path, id: &str) -> Value {
    let target_id = id.trim();
    let dsh_cli_available = find_binary_on_path("dsh").is_some();
    let mut warnings: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut render_modes: Vec<String> = Vec::new();

    let record = store
        .get_module_record::<PluginRecord>(KIND_PLUGIN, target_id)
        .ok()
        .flatten();
    let dir = resolve_plugin_dir_for_id(store, workspace_root, target_id);

    if record.is_none() && dir.is_none() {
        errors.push(format!("plugin not found: {target_id}"));
        return json!({
            "ok": false,
            "plugin_id": target_id,
            "runtime": "unknown",
            "render_modes": [],
            "pages": [],
            "dsh_cli_available": dsh_cli_available,
            "warnings": warnings,
            "errors": errors
        });
    }

    let runtime = record
        .as_ref()
        .and_then(|r| {
            r.capabilities
                .iter()
                .find_map(|c| c.strip_prefix("runtime:"))
        })
        .unwrap_or("dsh")
        .to_string();

    let mut pages = Vec::new();
    if let Some(ref plugin_dir) = dir {
        let nola_path = plugin_dir.join("nola-plugin.json");
        let pkg_path = plugin_dir.join("package.json");
        let nola_manifest = if nola_path.exists() {
            match fs::read_to_string(&nola_path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
            {
                Ok(v) => Some(v),
                Err(e) => {
                    errors.push(format!("invalid nola-plugin.json: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let pkg_manifest = if pkg_path.exists() {
            match fs::read_to_string(&pkg_path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
            {
                Ok(v) => Some(v),
                Err(e) => {
                    errors.push(format!("invalid package.json: {e}"));
                    None
                }
            }
        } else {
            None
        };
        if nola_manifest.is_none() && pkg_manifest.is_none() && errors.is_empty() {
            errors.push("plugin directory missing nola-plugin.json or package.json".into());
        }

        let folder = plugin_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(target_id);
        pages = discover_plugin_pages_in_dir(
            plugin_dir,
            folder,
            target_id,
            nola_manifest.as_ref(),
            pkg_manifest.as_ref(),
            dsh_cli_available,
        );

        for p in &pages {
            let mode = p["render_mode"].as_str().unwrap_or("html").to_string();
            if !render_modes.contains(&mode) {
                render_modes.push(mode.clone());
            }
            let entry = p["entry"].as_str().unwrap_or("");
            let url_str = p["url"].as_str().unwrap_or("");
            match mode.as_str() {
                "html" => {
                    if !entry.is_empty() {
                        if let Err(e) = read_safe_regular_plugin_file(plugin_dir, entry) {
                            errors.push(format!("page '{}': {e}", p["id"].as_str().unwrap_or("")));
                        }
                    }
                }
                "a2ui" => {
                    if !entry.is_empty() {
                        match read_safe_regular_plugin_file(plugin_dir, entry) {
                            Ok(raw) => {
                                if let Err(e) = serde_json::from_str::<Value>(&raw) {
                                    errors.push(format!(
                                        "page '{}': invalid a2ui JSON: {e}",
                                        p["id"].as_str().unwrap_or("")
                                    ));
                                }
                            }
                            Err(e) => errors.push(format!("page '{}': {e}", p["id"].as_str().unwrap_or(""))),
                        }
                    }
                }
                "local_service" => {
                    match Url::parse(url_str) {
                        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") && is_loopback_parsed_url(&parsed) => {}
                        _ => errors.push(format!(
                            "page '{}': local_service URL '{}' must be loopback http(s)",
                            p["id"].as_str().unwrap_or(""),
                            url_str
                        )),
                    }
                }
                "dsh_cordis" => {
                    if !dsh_cli_available {
                        warnings.push(
                            "dsh CLI (@deepseek-ai/dsh) is not installed on PATH; install @deepseek-ai/dsh to run dsh_cordis pages".into(),
                        );
                    }
                }
                _ => {}
            }
        }
    } else if record.is_some() {
        warnings.push("plugin is registered without a local staged directory".into());
    }

    json!({
        "ok": errors.is_empty(),
        "plugin_id": target_id,
        "runtime": runtime,
        "render_modes": render_modes,
        "pages": pages,
        "dsh_cli_available": dsh_cli_available,
        "warnings": warnings,
        "errors": errors
    })
}

/// Scan `<workspace>/.nola/plugins/*` (`nola-plugin.json` and `package.json`), merge persisted
/// `PluginRecord`s, probe `pi`/`dsh` CLI availability on `PATH`, and return `{profiles, plugins}`
/// matching `HarnessPlugins.svelte`.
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

    if let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let folder_name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("plugin")
                .to_string();
            if folder_name.starts_with('.') {
                continue;
            }
            let manifest_path = dir.join("nola-plugin.json");
            let pkg_path = dir.join("package.json");
            let nola_manifest = read_json_file(&manifest_path);
            let pkg_manifest = read_json_file(&pkg_path);
            if nola_manifest.is_none() && pkg_manifest.is_none() {
                continue;
            }
            let empty_obj = json!({});
            let primary = nola_manifest
                .as_ref()
                .or(pkg_manifest.as_ref())
                .unwrap_or(&empty_obj);
            let id = nola_manifest
                .as_ref()
                .map(|m| plugin_manifest_id(m, &folder_name))
                .unwrap_or_else(|| folder_name.clone());
            let m = Args(primary);
            let name = nola_manifest
                .as_ref()
                .and_then(|n| n.get("name").and_then(Value::as_str))
                .or_else(|| {
                    pkg_manifest.as_ref().and_then(|p| {
                        p.get("dsh")
                            .and_then(|d| d.get("displayName"))
                            .or_else(|| p.get("name"))
                            .and_then(Value::as_str)
                    })
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&id)
                .to_string();
            let version = m.str_or("version", "0.1.0").to_string();
            let stored = records.iter().find(|record| record.id == id);
            let scope = |prefix: &str| {
                stored.and_then(|r| r.capabilities.iter().find_map(|cap| cap.strip_prefix(prefix)))
            };
            let runtime = scope("runtime:").or_else(|| m.str("runtime")).unwrap_or("dsh");
            let profile = scope("profile:").or_else(|| m.str("profile")).unwrap_or("web");
            let source = scope("source:")
                .or_else(|| m.str("source"))
                .map(str::to_string)
                .unwrap_or_else(|| format!("{name}@{version}"));

            let pages: Vec<Value> = discover_plugin_pages_in_dir(
                &dir,
                &folder_name,
                &id,
                nola_manifest.as_ref(),
                pkg_manifest.as_ref(),
                dsh_available,
            )
            .into_iter()
            .map(|p| {
                json!({
                    "id": p["id"],
                    "title": p["title"],
                    "render_mode": p["render_mode"]
                })
            })
            .collect();
            let links: Vec<Value> = primary
                .get("links")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|l| {
                            let url = l.get("url").and_then(Value::as_str)?;
                            let title = l.get("title").and_then(Value::as_str).unwrap_or(url);
                            Some(json!({ "title": title, "url": url }))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let enabled = plugin_enabled_state(&records, &id, &folder_name, primary);
            let pkg_entry = json!({
                "id": id,
                "enabled": enabled,
                "source": source,
                "pages": if enabled { pages } else { Vec::new() },
                "links": if enabled { links } else { Vec::new() }
            });
            match (runtime, profile) {
                ("pi", _) => pi_packages.push(pkg_entry),
                (_, "terminal") => dsh_term_packages.push(pkg_entry),
                _ => dsh_web_packages.push(pkg_entry),
            }

            let effective_manifest_path = if nola_manifest.is_some() {
                manifest_path
            } else {
                pkg_path
            };
            discovered_plugins.push(json!({
                "id": id,
                "name": name,
                "version": version,
                "entry_path": stored.map(|s| s.entry_path.as_str()).unwrap_or_else(|| m.str_or("entry_path", "")),
                "manifest_path": effective_manifest_path.display().to_string(),
                "enabled": enabled,
                "capabilities": stored
                    .map(|s| json!(s.capabilities))
                    .unwrap_or_else(|| primary.get("capabilities").cloned().unwrap_or_else(|| json!([]))),
                "dsh_cli_available": dsh_available,
                "source": "manifest"
            }));
        }
    }

    for rec in records {
        if discovered_plugins.iter().any(|p| p["id"] == rec.id) {
            continue;
        }
        let src = if rec.id.starts_with("harness:") {
            rec.name.clone()
        } else {
            format!("{}@{}", rec.name, rec.version)
        };
        let pkg_entry = json!({ "id": rec.id, "enabled": rec.enabled, "source": src, "pages": [], "links": [] });
        let has_cap = |needle: &str| rec.capabilities.iter().any(|c| c.trim().eq_ignore_ascii_case(needle));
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
            "dsh_cli_available": dsh_available,
            "source": "store"
        }));
    }

    json!({
        "profiles": [
            { "runtime": "pi", "profile": "pi", "available": pi_available, "packages": pi_packages },
            { "runtime": "dsh", "profile": "web", "available": dsh_available, "packages": dsh_web_packages },
            { "runtime": "dsh", "profile": "terminal", "available": dsh_available, "packages": dsh_term_packages }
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
        if !dir.is_dir() || package.starts_with('.') {
            continue;
        }
        let manifest = read_json_file(&dir.join("nola-plugin.json")).unwrap_or(Value::Null);
        let id = plugin_manifest_id(&manifest, package);
        if plugin_enabled_state(records, &id, package, &manifest) {
            pages.extend(plugin_page_documents(&dir, package, &id, &manifest));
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
            .get("entry")
            .or_else(|| item.get("html_path"))
            .or_else(|| item.get("file"))
            .and_then(|v| v.as_str())
        {
            read_safe_regular_plugin_file(dir, rel_file).unwrap_or_default()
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
        deferred_spec(
            "local_model_manage",
            "Register, list, probe hardware/engines, search HuggingFace hub, download/resume, run setup, recommend, start/stop, or delete local LLM engines (llama.cpp/Ollama/vLLM/MLX/LM Studio).",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "register", "list", "probe", "hardware", "engine_status", "recommend",
                            "search_hub", "setup", "start", "stop", "running",
                            "download_start", "download_status", "download_cancel", "delete"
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
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        match a.action() {
            "register" => {
                let rec = LocalModelRecord {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_or("name", "local-model").to_string(),
                    engine: a.str_or("engine", "llama.cpp").to_string(),
                    path: a.str("path").map(str::to_string),
                    size_bytes: a.u64("size_bytes").unwrap_or(0),
                    quantization: a.str("quantization").map(str::to_string),
                    installed: true,
                    updated_at_ms: now_ms(),
                };
                upsert_record_res(
                    &self.suite,
                    KIND_LOCAL_MODEL,
                    &rec.id,
                    &rec,
                    format!("Registered local model '{}'", rec.name),
                    "local_model_error",
                )
            }
            "list" => list_records_res::<LocalModelRecord>(
                &self.suite,
                KIND_LOCAL_MODEL,
                "models",
                "local model",
                "local_model_error",
            ),
            "hardware" => ok_json(probe_hardware(), "Probed host hardware"),
            "engine_status" => {
                let st = probe_engine_status(a.str_or("engine", "llama.cpp"));
                let msg = Args(&st).str_or("message", "Engine probed").to_string();
                ok_json(st, msg)
            }
            "setup" => {
                let res = run_engine_setup_with_opt_in_and_variant(
                    a.str_or("engine", "llama.cpp"),
                    a.bool("opt_in_install", false),
                    a.str("variant"),
                );
                let msg = Args(&res).str_or("message", "Engine setup evaluated").to_string();
                ok_json(res, msg)
            }
            "recommend" => ok_json(
                recommend_local_models(&probe_hardware()),
                "Computed local model recommendations",
            ),
            "search_hub" => {
                let query = a.str_or("query", "");
                let engine = a.str_or("engine", "llama.cpp");
                match search_hub_models(query, engine, a.str("mirror_base")) {
                    Ok(models) => {
                        let count = models.len();
                        ok_json(
                            json!({"query": query, "engine": engine, "count": count, "models": models}),
                            format!("Found {count} hub model candidate(s)"),
                        )
                    }
                    Err(e) => err_tool("hub_search_error", e),
                }
            }
            "start" => {
                let id_arg = a.str_or("id", "");
                let stored = (!id_arg.is_empty())
                    .then(|| self.suite.get_record::<LocalModelRecord>(KIND_LOCAL_MODEL, id_arg).ok().flatten())
                    .flatten();
                let engine = a
                    .str("engine")
                    .map(str::to_string)
                    .or_else(|| stored.as_ref().map(|r| r.engine.clone()))
                    .unwrap_or_else(|| "llama.cpp".into());
                let model_path = a
                    .str_any(&["model_path", "path"])
                    .map(str::to_string)
                    .or_else(|| stored.as_ref().and_then(|r| r.path.clone()))
                    .or_else(|| stored.as_ref().map(|r| r.name.clone()))
                    .unwrap_or_default();
                let port = a.u64("port").and_then(|p| u16::try_from(p).ok()).unwrap_or(8081);
                let extra_args = a.str_list("extra_args");
                match LocalModelProcessManager::global()
                    .start_local_model(id_arg, &engine, &model_path, port, &extra_args)
                {
                    Ok(started) => ok_json(started, format!("Started local model server ({engine}) on port {port}")),
                    Err(e) => err_tool("start_failed", e),
                }
            }
            "stop" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match LocalModelProcessManager::global().stop_local_model(id) {
                    Ok(res) => ok_json(res, format!("Stop requested for local model '{id}'")),
                    Err(e) => err_tool("stop_failed", e),
                }
            }
            "download_start" => {
                if !ctx.network_allowed {
                    return err_tool("network_denied", "model download blocked by network policy");
                }
                let url = match a.req_str("url") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let dest_path = match a.req_str_any(&["dest_path", "path"], "dest_path") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let plan = ModelDownloadPlan {
                    id: a.str("download_id").map(str::to_string),
                    name: a.str_or("name", "local-model").to_string(),
                    engine: a.str_or("engine", "llama.cpp").to_string(),
                    url: url.to_string(),
                    dest_path: dest_path.to_string(),
                    sha256: a.str("sha256").map(str::to_string),
                    quantization: a.str("quantization").map(str::to_string),
                    expected_bytes: a.u64("expected_bytes"),
                };
                match ModelDownloadManager::global().start_download(&self.suite.store, plan) {
                    Ok(st) => ok_val(&st, format!("Started model download '{}'", st.download_id)),
                    Err(e) => err_tool("download_error", e),
                }
            }
            "download_status" => ok_json(
                ModelDownloadManager::global().current_status(&self.suite.store),
                "Fetched model download status",
            ),
            "download_cancel" => {
                let dl_id = match a.req_str_any(&["download_id", "id"], "download_id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match ModelDownloadManager::global().cancel_download(&self.suite.store, Some(dl_id)) {
                    Ok(res) => ok_json(res, format!("Cancelled model download '{dl_id}'")),
                    Err(e) => err_tool("download_error", e),
                }
            }
            "running" => {
                let running = LocalModelProcessManager::global().list_running_models();
                let count = running.len();
                ok_json(
                    json!({"count": count, "running": running}),
                    format!("{count} local model server(s) running"),
                )
            }
            "probe" => {
                let endpoint = a.str_or("endpoint", "http://127.0.0.1:8081");
                let raw_url = format!("{}/v1/models", endpoint.trim_end_matches('/'));
                let parsed = match Url::parse(&raw_url) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => u,
                    _ => return err_tool("invalid_endpoint", "endpoint must be a valid http(s) URL"),
                };
                if !is_loopback_parsed_url(&parsed) {
                    if !ctx.network_allowed {
                        return err_tool(
                            "network_denied",
                            "non-loopback endpoint probe blocked by network policy",
                        );
                    }
                    if let Err(e) = nola_tools::web::resolve_and_validate_public_url(&raw_url) {
                        return err_tool("ssrf_blocked", e);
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
                        ok_json(
                            json!({"endpoint": endpoint, "reachable": true, "models": body}),
                            format!("Probed local endpoint {endpoint}"),
                        )
                    }
                    Ok(resp) => err_tool("probe_failed", format!("{raw_url} returned HTTP {}", resp.status())),
                    Err(e) => err_tool("probe_error", e.to_string()),
                }
            }
            "delete" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                delete_record_res(&self.suite, KIND_LOCAL_MODEL, id, "local model", "local_model_error")
            }
            other => unsupported_action("local_model", other),
        }
    }
}

struct PluginManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for PluginManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "plugin_manage",
            "Install, test, reconcile, list, inspect interactive pages/catalog, register, or remove plugins. When the user gives a plugin URL, GitHub repository URL, npm package, or local plugin directory in natural language, call action='install' with source=<url|pkg|path>, then call action='test' with id=<plugin_id> to verify the plugin and discovered pages, and call action='pages' to inspect interactive pages.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["register", "install", "test", "reconcile", "list", "catalog", "pages", "delete"] },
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
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        match a.action() {
            "register" => {
                let rec = PluginRecord {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_or("name", "plugin").to_string(),
                    version: a.str_or("version", "0.1.0").to_string(),
                    entry_path: a.str_or("entry_path", "").to_string(),
                    enabled: true,
                    capabilities: Vec::new(),
                };
                upsert_record_res(
                    &self.suite,
                    KIND_PLUGIN,
                    &rec.id,
                    &rec,
                    format!("Registered plugin '{}'", rec.name),
                    "plugin_error",
                )
            }
            "install" => {
                let source = match a.req_str("source") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match install_plugin_package(
                    &self.suite.store,
                    &self.suite.workspace_root,
                    a.str_or("runtime", "dsh"),
                    a.str_or("profile", "web"),
                    source,
                ) {
                    Ok(rec) => ok_val(&rec, format!("Installed plugin '{}'", rec.name)),
                    Err(e) => err_tool("plugin_install_error", e),
                }
            }
            "test" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let report = test_plugin(&self.suite.store, &self.suite.workspace_root, id);
                if report["ok"].as_bool() == Some(true) {
                    let count = report["pages"].as_array().map_or(0, Vec::len);
                    ok_json(
                        report,
                        format!("Verified plugin '{id}' ({count} interactive page(s) discovered)"),
                    )
                } else {
                    let msg = report["errors"]
                        .as_array()
                        .and_then(|arr| arr.first())
                        .and_then(Value::as_str)
                        .unwrap_or("plugin smoke test failed")
                        .to_string();
                    ToolExecutionResult::err_structured("plugin_test_failed", msg, Some(report))
                }
            }
            "reconcile" => {
                let summary =
                    reconcile_enabled_plugins(&self.suite.store, &self.suite.workspace_root);
                ok_val(&summary, format!("Reconciled {} enabled plugin(s)", summary.enabled_plugins.len()))
            }
            "list" => list_records_res::<PluginRecord>(&self.suite, KIND_PLUGIN, "plugins", "plugin", "plugin_error"),
            "catalog" => ok_json(
                list_harness_plugins(Some(&self.suite.store), &self.suite.workspace_root),
                "Loaded harness plugin catalog",
            ),
            "pages" => {
                let pages = list_plugin_pages(&self.suite.store, &self.suite.workspace_root);
                let count = pages.len();
                ok_json(
                    json!({"count": count, "pages": pages}),
                    format!("Discovered {count} interactive plugin page(s)"),
                )
            }
            "delete" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match remove_plugin_package(&self.suite, id) {
                    Ok(deleted) => ok_json(json!({"id": id, "deleted": deleted}), format!("Deleted plugin '{id}'")),
                    Err(e) => err_tool("plugin_error", e.to_string()),
                }
            }
            other => unsupported_action("plugin", other),
        }
    }
}
