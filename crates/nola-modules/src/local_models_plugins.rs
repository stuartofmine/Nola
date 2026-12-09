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

impl RunningLocalModel {
    fn kill_and_wait(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "engine": self.engine,
            "model": self.model,
            "port": self.port,
            "endpoint": self.endpoint,
            "pid": self.child.id(),
            "binaryPath": self.binary_path,
            "startedAtMs": self.started_at_ms
        })
    }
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
                return Err("local_model_not_ready".into());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn list_running_models(&self) -> Vec<Value> {
        let Ok(mut guard) = self.processes.lock() else {
            return Vec::new();
        };
        guard.retain(|_, entry| !matches!(entry.child.try_wait(), Ok(Some(_))));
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
            json!({
                "repository": repo,
                "revision": revision,
                "source": catalog_source,
                "variant": variant,
                "quantized": true,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": 8192,
                "nativeContextTokens": native_ctx,
                "contextLimitReason": "starter_context",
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
            json!({
                "repository": repo,
                "revision": revision,
                "source": catalog_source,
                "variant": variant,
                "quantized": quantized,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": 32_768,
                "nativeContextTokens": native_ctx,
                "contextLimitReason": "starter_context",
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
    #[cfg(test)]
    dirs.push(std::env::temp_dir());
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
        if let Ok(mut guard) = self.latest.lock() {
            if let Some(ref mut st) = *guard {
                if st.download_id == download_id && st.status == "downloading" {
                    st.status = "cancelled".into();
                    st.updated_at_ms = now_ms();
                }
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

#[cfg(test)]
fn official_llama_cpp_release_assets_for(
    os: &str,
    arch: &str,
    hardware: &Value,
    backend_override: Option<&str>,
) -> Option<(&'static str, Vec<String>)> {
    let base = env_non_empty("NOLA_LLAMA_RELEASE_BASE")
        .unwrap_or_else(|| "https://github.com/ggml-org/llama.cpp/releases/download".to_string());
    let tag = llama_cpp_release_tag();
    let (has_nvidia, has_amd_or_intel) = detect_gpu_vendor_flags(hardware);
    let variants = available_llama_cpp_variants_for(os, arch, has_nvidia, has_amd_or_intel);
    if variants.is_empty() {
        return None;
    }
    let backend_pref = backend_override
        .map(|s| s.trim().to_ascii_lowercase())
        .or_else(|| env_non_empty("NOLA_LLAMA_BACKEND").map(|s| s.to_ascii_lowercase()))
        .unwrap_or_default();
    let chosen = if !backend_pref.is_empty() {
        variants
            .iter()
            .find(|v| v.backend.eq_ignore_ascii_case(&backend_pref))
            .or_else(|| variants.iter().find(|v| v.recommended))
            .or_else(|| variants.first())?
    } else {
        variants
            .iter()
            .find(|v| v.recommended)
            .or_else(|| variants.first())?
    };
    let kind = if chosen.assets.first().is_some_and(|a| a.ends_with(".zip")) {
        "zip"
    } else {
        "tar.gz"
    };
    let urls = chosen
        .assets
        .iter()
        .map(|f| format!("{}/{}/{}", base.trim_end_matches('/'), tag, f))
        .collect();
    Some((kind, urls))
}

fn install_managed_llama_cpp_runtime_variant(
    variant_id: Option<&str>,
) -> Result<(PathBuf, LlamaRuntimeVariant), String> {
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
    let download_res: Result<(), String> = (|| {
        for (idx, asset) in variant.assets.iter().enumerate() {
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
            let is_zip = asset.ends_with(".zip");
            let archive_path = staging_dir.join(if is_zip {
                format!("llama-release-{idx}.zip")
            } else {
                format!("llama-release-{idx}.tar.gz")
            });
            {
                let mut out = fs::File::create(&archive_path)
                    .map_err(|e| format!("failed to write archive: {e}"))?;
                let mut limited = resp.take(1024 * 1024 * 1024);
                std::io::copy(&mut limited, &mut out)
                    .map_err(|e| format!("failed to save archive: {e}"))?;
            }
            staged_archives.push((archive_path, is_zip));
        }
        Ok(())
    })();

    if let Err(err) = download_res {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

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
    let a = Args(raw);
    let name = a
        .str_any_trimmed(&["name", "id"])
        .ok_or_else(|| format!("plugin '{plugin_id}' MCP entry missing name/id"))?
        .to_string();
    let id = a
        .str_trimmed("id")
        .map(str::to_string)
        .unwrap_or_else(|| format!("plugin:{plugin_id}:{name}"));
    let transport = match a.str_or("transport", "").to_ascii_lowercase().as_str() {
        "streamable_http" | "http" => McpTransport::StreamableHttp,
        "server_sent_events" | "sse" => McpTransport::ServerSentEvents,
        _ if a.str("url").is_some() => McpTransport::StreamableHttp,
        _ => McpTransport::Stdio,
    };
    Ok(McpServerConfig {
        id,
        name,
        transport,
        enabled: a.bool("enabled", true),
        command: a.str("command").map(str::to_string),
        args: a.str_list("args"),
        env: a.str_map("env"),
        url: a.str("url").map(str::to_string),
        headers: a.str_map("headers"),
        oauth_client_id: a.str("oauth_client_id").map(str::to_string),
        oauth_scopes: a.str_list("oauth_scopes"),
    })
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

    if let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) {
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
            let folder_name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("plugin").to_string();
            let id = plugin_manifest_id(&manifest, &folder_name);
            let m = Args(&manifest);
            let name = m.str_trimmed("name").unwrap_or(&id).to_string();
            let version = m.str_or("version", "0.1.0").to_string();
            let stored = records.iter().find(|record| record.id == id);
            let scope = |prefix: &str| {
                stored.and_then(|r| r.capabilities.iter().find_map(|cap| cap.strip_prefix(prefix)))
            };
            let runtime = scope("runtime:").or_else(|| m.str("runtime")).unwrap_or("dsh");
            let profile = scope("profile:").or_else(|| m.str("profile")).unwrap_or("web");
            let source = m.str("source").map(str::to_string).unwrap_or_else(|| format!("{name}@{version}"));

            let pages: Vec<Value> = manifest
                .get("pages")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            let pid = p.get("id").and_then(Value::as_str)?;
                            let title = p.get("title").and_then(Value::as_str).unwrap_or(pid);
                            Some(json!({ "id": pid, "title": title }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let links: Vec<Value> = manifest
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

            let enabled = plugin_enabled_state(&records, &id, &folder_name, &manifest);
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

            discovered_plugins.push(json!({
                "id": id,
                "name": name,
                "version": version,
                "entry_path": m.str_or("entry_path", ""),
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
        if !dir.is_dir() {
            continue;
        }
        let manifest = fs::read(dir.join("nola-plugin.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .unwrap_or(Value::Null);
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
                match ModelDownloadManager::global().cancel_download(&self.suite.store, dl_id) {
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
            "Register, install, reconcile, list, inspect harness catalog/pages, or remove Harness Plugins.",
            json!({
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
                let records = match self.suite.list_records::<PluginRecord>(KIND_PLUGIN) {
                    Ok(records) => records,
                    Err(err) => return err_tool("plugin_error", err.to_string()),
                };
                let pages = active_desktop_plugin_pages(&self.suite.workspace_root, &records);
                let count = pages.len();
                ok_json(
                    json!({"count": count, "pages": pages}),
                    format!("Discovered {count} desktop plugin page(s)"),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn with_env_override<R>(key: &str, val: &str, f: impl FnOnce() -> R) -> R {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, val);
        let res = f();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        res
    }

    fn put_plugin_rec(store: &Store, id: &str, name: &str, version: &str, enabled: bool, caps: &[&str]) {
        store
            .put_module_record(
                KIND_PLUGIN,
                id,
                &PluginRecord {
                    id: id.into(),
                    name: name.into(),
                    version: version.into(),
                    entry_path: "".into(),
                    enabled,
                    capabilities: caps.iter().map(|s| (*s).into()).collect(),
                },
            )
            .unwrap();
    }

    fn test_dl_plan(id: Option<&str>, name: &str, url: String, dest: &Path, expected_bytes: Option<u64>) -> ModelDownloadPlan {
        ModelDownloadPlan {
            id: id.map(str::to_string),
            name: name.into(),
            engine: "llama.cpp".into(),
            url,
            dest_path: dest.display().to_string(),
            sha256: None,
            quantization: None,
            expected_bytes,
        }
    }

    fn wait_download_terminal(mgr: &ModelDownloadManager, store: &Store, match_id: Option<&str>) -> Value {
        let mut final_status = json!({});
        for _ in 0..100 {
            let cur = mgr.current_status(store);
            if match_id.is_none_or(|id| cur["id"].as_str() == Some(id)) {
                final_status = cur;
                if matches!(
                    final_status["status"].as_str(),
                    Some("installed") | Some("completed") | Some("failed") | Some("cancelled")
                ) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        final_status
    }

    fn spawn_one_shot_http(
        handler: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
    ) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let resp = handler(&req_str);
                let _ = stream.write_all(&resp);
                let _ = stream.flush();
            }
        });
        (addr, handle)
    }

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
        assert!(!local_inference_launch("ollama", weights.path(), &[]));
        assert!(!local_inference_launch("llama.cpp", weights.path(), &["--rpc".into(), "otherhost:50052".into()]));
        assert!(local_inference_launch("mlx", weights.path(), &[]));

        // Unknown engine is never faked as ready
        let bogus = probe_engine_status("nonexistent-engine-xyz");
        assert_eq!(bogus["ready"], false);
        assert!(bogus["binaryPath"].is_null());

        // Non-existent override path for llama-server must report ready: false
        let st = with_env_override("NOLA_LLAMA_SERVER", "/definitely/missing/llama-server", || {
            probe_engine_status("llama.cpp")
        });
        if st["binaryPath"].is_null() {
            assert_eq!(st["ready"], false);
        }

        // Recommendations scale with hardware
        let recs = recommend_local_models(&hw);
        assert!(recs["candidates"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn recommended_artifacts_respect_backend_capacity_and_source() {
        let hw = json!({
            "memoryBytes": 8_000_000_000u64, "gpuMemoryBytes": 16_000_000_000u64,
            "freeDiskBytes": 20_000_000_000u64, "llamaBackend": "cpu",
        });
        let cpu = recommend_local_models_for_source(&hw, "modelscope");
        let cpu_items = cpu["candidates"].as_array().unwrap();
        assert_eq!(cpu_items.len(), 2);
        assert_eq!(cpu_items[0]["plan"]["device"], "cpu");
        assert_eq!(cpu_items[0]["plan"]["source"], "modelscope");
        assert_eq!(cpu_items[0]["plan"]["files"][0]["bytes"], json!(2_740_937_888u64));

        let mut hw = hw;
        hw["llamaBackend"] = json!("cuda");
        let gpu = recommend_local_models_for_source(&hw, "huggingface");
        let gpu_items = gpu["candidates"].as_array().unwrap();
        assert_eq!(gpu_items.len(), 3);
        assert_eq!(gpu_items[0]["plan"]["device"], "gpu");
        assert_eq!(gpu_items[0]["repository"], "bartowski/Qwen_Qwen3.5-9B-GGUF");
        assert_eq!(gpu_items[0]["contextTokens"], 8192);
        assert_eq!(gpu_items[0]["plan"]["files"][0]["sha256"].as_str().unwrap().len(), 64);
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
        put_plugin_rec(&store, "p-pi", "pi-tool", "1.0.0", true, &["pi"]);
        put_plugin_rec(&store, "p-term", "term-tool", "1.0.0", true, &["terminal"]);
        let cat2 = list_harness_plugins(Some(&store), dir.path());
        let profiles = cat2["profiles"].as_array().unwrap();
        assert_eq!(profiles[0]["packages"].as_array().unwrap().len(), 1);
        assert_eq!(profiles[2]["packages"].as_array().unwrap().len(), 1);

        // SQLite PluginRecord `enabled = false` overrides manifest default `enabled = true`.
        put_plugin_rec(&store, "metrics-ui", "Metrics UI", "1.2.0", false, &[]);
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
        assert_eq!(lms_st["canInstall"], false);
        let setup_missing = run_engine_setup_with_opt_in("nonexistent-engine-xyz", false);
        assert_eq!(setup_missing["ready"], false);
        assert!(!setup_missing["steps"].as_array().unwrap().is_empty());

        // 2. Hub search falls back cleanly to curated models when mirror is unreachable
        let hub_results = search_hub_models("qwen", "llama.cpp", Some("http://127.0.0.1:1")).unwrap();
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
        let server_payload = payload.clone();
        let (addr, server_thread) = spawn_one_shot_http(move |req_str| {
            let range_start = req_str
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("range: bytes=")
                        .and_then(|rest| rest.split('-').next()?.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            let slice = &server_payload[range_start.min(server_payload.len())..];
            let header = if range_start > 0 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                    slice.len(), range_start, server_payload.len() - 1, server_payload.len()
                )
            } else {
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", slice.len())
            };
            let mut resp = header.into_bytes();
            resp.extend_from_slice(slice);
            resp
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let dest_path = dir.path().join("models/test.gguf");
        fs::create_dir_all(dest_path.parent().unwrap()).unwrap();
        // Pre-seed first 10 bytes in .part to verify Range resume!
        let part_path = PathBuf::from(format!("{}.part", dest_path.display()));
        fs::write(&part_path, &payload[..10]).unwrap();

        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        let mut plan = test_dl_plan(Some("dl-resume-1"), "test-gguf", format!("http://{addr}/test.gguf"), &dest_path, Some(payload.len() as u64));
        plan.sha256 = Some(expected_sha.clone());
        plan.quantization = Some("Q4_K_M".into());
        let started = mgr.start_download(&store, plan).unwrap();
        assert_eq!(started.download_id, "dl-resume-1");

        let final_status = wait_download_terminal(mgr, &store, None);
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

        let installed = install_plugin_package(&store, dir.path(), "dsh", "web", &src_plugin.display().to_string()).unwrap();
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
        let overridden = with_env_override("NOLA_LLAMA_SERVER", "/definitely/missing/llama-server", || {
            probe_engine_status("llama.cpp")
        });
        if overridden["ready"] == false {
            assert_eq!(overridden["reason"], "invalid_override");
        }

        // 2. Direct redirect target validator blocks HTTP downgrade & private/loopback/metadata IPs
        let base = Url::parse("https://huggingface.co/owner/repo/resolve/main/model.gguf").unwrap();
        assert!(validate_download_redirect_target(&base, "http://huggingface.co/model.gguf").is_err());
        assert!(validate_download_redirect_target(&base, "https://127.0.0.1/secret").is_err());
        assert!(validate_download_redirect_target(&base, "https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_download_redirect_target(&base, "http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_download_redirect_target(&base, "file:///etc/passwd").is_err());

        // 3. End-to-end download blocks SSRF 302 redirect to metadata IP
        let (addr, server) = spawn_one_shot_http(|_| {
            b"HTTP/1.1 302 Found\r\nLocation: https://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        });
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let dest_path = dir.path().join("redirected.gguf");
        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        mgr.start_download(
            &store,
            test_dl_plan(Some("dl-ssrf-redir"), "ssrf-test", format!("http://{addr}/model.gguf"), &dest_path, None),
        )
        .unwrap();
        let final_status = wait_download_terminal(mgr, &store, None);
        let _ = server.join();
        assert_eq!(final_status["status"], "failed", "SSRF redirect must fail: {final_status}");
        assert!(final_status["error"].as_str().unwrap_or("").contains("SSRF"), "expected SSRF error, got: {final_status}");
        assert!(!dest_path.exists());

        // 4. dest_path confinement rejects .., sensitive paths, and symlink escapes
        assert!(safe_model_dest_path(dir.path(), "../escape.gguf").is_err());
        assert!(safe_model_dest_path(dir.path(), "/etc/passwd").is_err());
        assert!(safe_model_dest_path(dir.path(), ".ssh/authorized_keys").is_err());
        assert!(safe_model_dest_path(dir.path(), "vault.json").is_err());
        assert!(safe_model_dest_path(dir.path(), "nested/ok.gguf").is_ok());
        for (name, rel) in [("bad", "../escape.gguf"), ("bad-ssh", ".ssh/authorized_keys")] {
            assert!(mgr
                .start_download(&store, test_dl_plan(None, name, "http://127.0.0.1:9/a.gguf".into(), &dir.path().join(rel), None))
                .is_err());
        }

        // 5. Plugin entry_path traversal, symlink, and -flag CLI injection rejection
        let bad_trav = dir.path().join("bad-plugin-trav");
        fs::create_dir_all(&bad_trav).unwrap();
        fs::write(bad_trav.join("nola-plugin.json"), r#"{"id":"bad-trav","name":"Bad","entry_path":"../../etc/passwd"}"#).unwrap();
        let trav_err = install_plugin_package(&store, dir.path(), "dsh", "web", &bad_trav.display().to_string()).unwrap_err();
        assert!(trav_err.contains("entry_path"), "got: {trav_err}");

        #[cfg(unix)]
        {
            let outside_secret = dir.path().join("outside.js");
            fs::write(&outside_secret, "secret").unwrap();
            let bad_sym = dir.path().join("bad-plugin-sym");
            fs::create_dir_all(&bad_sym).unwrap();
            std::os::unix::fs::symlink(&outside_secret, bad_sym.join("entry.js")).unwrap();
            fs::write(bad_sym.join("nola-plugin.json"), r#"{"id":"bad-sym","name":"BadSym","entry_path":"entry.js"}"#).unwrap();
            let sym_err = install_plugin_package(&store, dir.path(), "dsh", "web", &bad_sym.display().to_string()).unwrap_err();
            assert!(sym_err.contains("symlink"), "got: {sym_err}");
        }

        let flag_err = install_plugin_package(&store, dir.path(), "dsh", "web", "--malicious-flag=1").unwrap_err();
        assert!(flag_err.contains("must not start with '-'"), "expected flag rejection, got: {flag_err}");
    }

    #[test]
    fn p1_58_model_download_enforces_byte_cap_and_no_300s_cap() {
        assert_eq!(effective_model_download_cap(None), MAX_MODEL_DOWNLOAD_BYTES);
        assert_eq!(effective_model_download_cap(Some(0)), MAX_MODEL_DOWNLOAD_BYTES);
        assert_eq!(effective_model_download_cap(Some(1024)), 1024);
        assert_eq!(effective_model_download_cap(Some(MAX_MODEL_DOWNLOAD_BYTES + 1)), MAX_MODEL_DOWNLOAD_BYTES);

        // Start a local loopback HTTP server returning 64 bytes while expected_bytes is 16.
        let (addr, srv) = spawn_one_shot_http(|_| {
            let mut resp = format!("HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\n").into_bytes();
            resp.extend_from_slice(&[b'A'; 64]);
            resp
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let mgr: &'static ModelDownloadManager = Box::leak(Box::new(ModelDownloadManager::new()));
        let dest = dir.path().join("oversized.gguf");
        let state = mgr
            .start_download(&store, test_dl_plan(None, "oversized", format!("http://{addr}/oversized.gguf"), &dest, Some(16)))
            .unwrap();

        let cur = wait_download_terminal(mgr, &store, Some(&state.id));
        let _ = srv.join();
        assert_eq!(cur["status"], "failed");
        assert!(
            cur["error"].as_str().unwrap_or("").contains("exceeds maximum allowed"),
            "unexpected error: {:?}",
            cur["error"]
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

    #[test]
    fn local_inference_launch_accepts_flash_attn_value_and_vllm_max_model_len() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let llama_args = vec![
            "--ctx-size".into(),
            "8192".into(),
            "--flash-attn".into(),
            "on".into(),
        ];
        assert!(local_inference_launch("llama.cpp", tmp.path(), &llama_args));

        let vllm_args = vec!["--max-model-len".into(), "8192".into()];
        assert!(local_inference_launch("vllm", tmp.path(), &vllm_args));
    }

    #[test]
    fn managed_engine_runtime_dirs_and_recommendations_are_independent_for_llama_and_vllm() {
        let llama_dir = managed_engine_runtime_dir("llama.cpp");
        let vllm_dir = managed_engine_runtime_dir("vllm");
        assert_ne!(llama_dir, vllm_dir);
        assert!(llama_dir.ends_with("llama.cpp"));
        assert!(vllm_dir.ends_with("vllm"));

        let hw_large = json!({
            "memoryBytes": 256u64 * 1024 * 1024 * 1024,
            "gpuMemoryBytes": 256u64 * 1024 * 1024 * 1024,
            "unifiedMemory": true,
            "llamaBackend": "metal",
            "freeDiskBytes": 500u64 * 1024 * 1024 * 1024
        });
        let llama_recs = recommend_local_models_for_source(&hw_large, "huggingface");
        let llama_cands = llama_recs["candidates"].as_array().unwrap();
        assert!(
            llama_cands.len() >= 6,
            "expected modern multi-tier llama.cpp catalog, got {}",
            llama_cands.len()
        );
        assert!(llama_cands
            .iter()
            .all(|c| c["plan"]["engine"] == "llama.cpp" && c["source"] == "huggingface"));
        assert_eq!(llama_cands[0]["repository"], "unsloth/Qwen3.8-Flash-Next-GGUF");
        assert_eq!(llama_cands[1]["repository"], "ggml-org/Qwen4-35B-A3B-GGUF");

        let vllm_recs = recommend_vllm_models_for_source(&hw_large, "modelscope");
        let vllm_cands = vllm_recs["candidates"].as_array().unwrap();
        assert!(
            vllm_cands.len() >= 5,
            "expected modern multi-tier vllm catalog, got {}",
            vllm_cands.len()
        );
        assert!(vllm_cands
            .iter()
            .all(|c| c["plan"]["engine"] == "vllm" && c["source"] == "modelscope"));
        assert_eq!(vllm_cands[0]["repository"], "Qwen/Qwen3.8-Flash-Next");
        assert_eq!(vllm_cands[1]["repository"], "Qwen/Qwen4-35B-A3B");
        assert!(vllm_cands
            .iter()
            .all(|c| c["plan"]["files"].as_array().unwrap().is_empty()));

        // Windows x86_64 + NVIDIA GPU must select BOTH llama CUDA zip AND cudart zip.
        let (kind, cuda_urls) = official_llama_cpp_release_assets_for(
            "windows",
            "x86_64",
            &json!({"gpu": "NVIDIA GeForce RTX 4090"}),
            None,
        )
        .unwrap();
        assert_eq!(kind, "zip");
        assert_eq!(cuda_urls.len(), 2);
        assert!(cuda_urls[0].contains("win-cuda-") && cuda_urls[0].ends_with("-x64.zip"));
        assert!(cuda_urls[1].contains("cudart-llama-bin-win-cuda-"));

        // Windows x86_64 + AMD GPU selects Vulkan; CPU-only selects win-cpu-x64.
        let (_, vulkan_urls) = official_llama_cpp_release_assets_for(
            "windows",
            "x86_64",
            &json!({"gpu": "AMD Radeon RX 7900 XTX"}),
            None,
        )
        .unwrap();
        assert_eq!(vulkan_urls.len(), 1);
        assert!(vulkan_urls[0].contains("win-vulkan-x64.zip"));

        let (_, cpu_urls) = official_llama_cpp_release_assets_for(
            "windows",
            "x86_64",
            &json!({}),
            None,
        )
        .unwrap();
        assert_eq!(cpu_urls.len(), 1);
        assert!(cpu_urls[0].contains("win-cpu-x64.zip"));
    }

    #[test]
    fn llama_cpp_variant_catalog_covers_all_targets_and_recommendations() {
        // macOS arm64 -> Metal recommended
        let mac_arm = available_llama_cpp_variants_for("macos", "aarch64", false, false);
        assert_eq!(mac_arm.len(), 1);
        assert_eq!(mac_arm[0].id, "macos-arm64-metal");
        assert_eq!(mac_arm[0].backend, "metal");
        assert!(mac_arm[0].recommended);
        assert_eq!(
            mac_arm[0].assets,
            vec![format!("llama-{LLAMA_CPP_RELEASE_TAG}-bin-macos-arm64.tar.gz")]
        );

        // macOS x64 -> CPU recommended
        let mac_x64 = available_llama_cpp_variants_for("macos", "x86_64", false, false);
        assert_eq!(mac_x64.len(), 1);
        assert_eq!(mac_x64[0].id, "macos-x64-cpu");
        assert_eq!(mac_x64[0].backend, "cpu");
        assert!(mac_x64[0].recommended);

        // Windows x64 with NVIDIA GPU -> CUDA recommended (with both llama + cudart zips)
        let win_nv = available_llama_cpp_variants_for("windows", "x86_64", true, false);
        assert_eq!(win_nv.len(), 3);
        let rec_nv = win_nv.iter().find(|v| v.recommended).unwrap();
        assert_eq!(rec_nv.id, "win-x64-cuda");
        assert_eq!(rec_nv.backend, "cuda");
        assert_eq!(rec_nv.assets.len(), 2);
        assert!(rec_nv.assets[0].contains("win-cuda-") && rec_nv.assets[0].ends_with("-x64.zip"));
        assert!(rec_nv.assets[1].contains("cudart-llama-bin-win-cuda-"));

        // Windows x64 with AMD/Intel GPU -> Vulkan recommended
        let win_vk = available_llama_cpp_variants_for("windows", "x86_64", false, true);
        assert_eq!(win_vk.len(), 3);
        let rec_vk = win_vk.iter().find(|v| v.recommended).unwrap();
        assert_eq!(rec_vk.id, "win-x64-vulkan");
        assert_eq!(rec_vk.backend, "vulkan");

        // Windows x64 without GPU -> CPU recommended
        let win_cpu = available_llama_cpp_variants_for("windows", "x86_64", false, false);
        assert_eq!(win_cpu.len(), 3);
        let rec_cpu = win_cpu.iter().find(|v| v.recommended).unwrap();
        assert_eq!(rec_cpu.id, "win-x64-cpu");
        assert_eq!(rec_cpu.backend, "cpu");

        // Windows ARM64 -> CPU recommended
        let win_arm = available_llama_cpp_variants_for("windows", "aarch64", false, false);
        assert_eq!(win_arm.len(), 1);
        assert_eq!(win_arm[0].id, "win-arm64-cpu");
        assert!(win_arm[0].recommended);

        // Linux x64 without GPU -> CPU recommended; with GPU -> Vulkan recommended
        let lin_x64_cpu = available_llama_cpp_variants_for("linux", "x86_64", false, false);
        assert_eq!(lin_x64_cpu.len(), 2);
        assert_eq!(
            lin_x64_cpu.iter().find(|v| v.recommended).unwrap().id,
            "linux-x64-cpu"
        );
        let lin_x64_gpu = available_llama_cpp_variants_for("linux", "x86_64", false, true);
        assert_eq!(
            lin_x64_gpu.iter().find(|v| v.recommended).unwrap().id,
            "linux-x64-vulkan"
        );

        // Linux ARM64 -> CPU recommended
        let lin_arm = available_llama_cpp_variants_for("linux", "aarch64", false, false);
        assert_eq!(lin_arm.len(), 1);
        assert_eq!(lin_arm[0].id, "linux-arm64-cpu");
        assert!(lin_arm[0].recommended);
    }

    #[test]
    fn probe_engine_status_llama_variants_and_remove_managed_runtime_work() {
        let tmp = tempfile::tempdir().unwrap();
        let runtimes_root = tmp.path().join("runtimes");
        let llama_dir = runtimes_root.join("llama.cpp");
        fs::create_dir_all(&llama_dir).unwrap();

        let bin_name = if cfg!(windows) {
            "llama-server.exe"
        } else {
            "llama-server"
        };
        let fake_bin = llama_dir.join(bin_name);
        fs::write(&fake_bin, b"#!/bin/sh\necho fake\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(
            llama_dir.join("runtime-meta.json"),
            json!({
                "variant": "macos-arm64-metal",
                "backend": "metal",
                "releaseTag": LLAMA_CPP_RELEASE_TAG,
                "installedAt": 1234567890
            })
            .to_string(),
        )
        .unwrap();

        with_env_override("NOLA_RUNTIMES_DIR", &runtimes_root.display().to_string(), || {
            let st = probe_engine_status("llama.cpp");
            assert_eq!(st["engine"], "llama.cpp");
            assert_eq!(st["releaseTag"], LLAMA_CPP_RELEASE_TAG);
            let variants = st["availableVariants"]
                .as_array()
                .expect("availableVariants must be an array");
            assert!(!variants.is_empty());
            assert!(st["recommendedVariant"].as_str().is_some());
            assert_eq!(st["installedVariant"], "macos-arm64-metal");
            assert_eq!(st["managed"], true);

            // Unknown variant returns a clean error when opted in
            let bad_setup = run_engine_setup_with_opt_in_and_variant(
                "llama.cpp",
                true,
                Some("nonexistent-variant-xyz"),
            );
            assert_eq!(bad_setup["attemptedInstall"], true);
            assert_eq!(bad_setup["ready"], false);
            assert!(
                bad_setup["error"]
                    .as_str()
                    .unwrap_or("")
                    .contains("unknown llama.cpp runtime variant"),
                "got: {bad_setup}"
            );

            // Removing managed runtime deletes the directory and clears installedVariant
            let after_remove = remove_managed_engine_runtime("llama.cpp").unwrap();
            assert!(!llama_dir.exists(), "managed runtime dir must be deleted");
            assert_eq!(after_remove["engine"], "llama.cpp");
            assert_eq!(after_remove["managed"], false);
            assert!(after_remove["installedVariant"].is_null());

            // Non-managed engine returns a clean error
            assert!(remove_managed_engine_runtime("ollama").is_err());
        });
    }
}
