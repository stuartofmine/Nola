// SPDX-License-Identifier: AGPL-3.0-only
//! Local Models hardware probe, engine runtime process manager, recommendations,
//! and Harness Plugins / Desktop Plugin Pages catalog.

pub mod bundle;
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
    std::env::var(key).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
fn env_any_non_empty(keys: &[&str]) -> Option<String> { keys.iter().find_map(|k| env_non_empty(k)) }

fn read_bounded_body(resp: reqwest::blocking::Response, limit: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    resp.take(limit + 1).read_to_end(&mut buf).ok()?;
    (buf.len() <= limit as usize).then_some(buf)
}

const MAX_PROBE_BODY_BYTES: u64 = 256 * 1024;
const MAX_PLUGIN_HTML_BYTES: usize = 4 * 1024 * 1024;
const CORDIS_MCP_BRIDGE_JS: &str = include_str!("cordis_bridge.mjs");
const MAX_PLUGIN_STAGED_FILES: usize = 8192;
const MAX_PLUGIN_STAGED_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PLUGIN_STAGED_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const KV_MODEL_DOWNLOAD_STATUS: &str = "local_model_download_status";
const KV_MODEL_DOWNLOADS_V2: &str = "local_model_downloads_v2";
const KV_PLUGIN_SIDEBAR_PREFS: &str = "plugin_sidebar_prefs";

pub const DEFAULT_LOCAL_CONTEXT_TOKENS: u32 = 262_144;
pub const MIN_LOCAL_CONTEXT_TOKENS: u32 = 65_536;

fn canonical_managed_engine(engine: &str) -> Option<&'static str> {
    match engine.trim().to_ascii_lowercase().as_str() {
        "llama.cpp" | "llama-server" | "llama" => Some("llama.cpp"),
        "vllm" => Some("vllm"),
        "mlx" | "mlx_lm" | "mlx_lm.server" => Some("mlx"),
        _ => None,
    }
}

fn resolve_hub_mirror_base(mirror_base: Option<&str>) -> String {
    mirror_base.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        .or_else(|| env_non_empty("NOLA_HF_MIRROR"))
        .unwrap_or_else(|| "https://huggingface.co".to_string())
}

fn validate_normal_rel_path<'a>(raw: &'a str, err_msg: impl FnOnce() -> String) -> Result<&'a Path, String> {
    let rel = Path::new(raw);
    if rel.is_absolute() || rel.components().count() == 0 || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(err_msg());
    }
    Ok(rel)
}

pub fn effective_default_local_context(native: Option<u32>) -> u32 {
    native.filter(|&n| n > 0).map_or(DEFAULT_LOCAL_CONTEXT_TOKENS, |n| DEFAULT_LOCAL_CONTEXT_TOKENS.min(n))
}
pub fn effective_min_local_context(native: Option<u32>) -> u32 {
    native.filter(|&n| n > 0).map_or(MIN_LOCAL_CONTEXT_TOKENS, |n| MIN_LOCAL_CONTEXT_TOKENS.min(n))
}

pub const KIND_LOCAL_MODEL: &str = "local_model";
pub const KIND_PLUGIN: &str = "plugin";

pub fn probe_hardware() -> Value {
    let cpu_cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (memory_bytes, available_memory_bytes) = detect_memory_bytes();
    let (gpu_name, gpu_memory_bytes, unified_memory) = detect_gpu(memory_bytes);
    json!({
        "os": std::env::consts::OS, "arch": std::env::consts::ARCH, "cpu": detect_cpu_model(),
        "cores": cpu_cores, "cpu_cores": cpu_cores,
        "memoryBytes": memory_bytes, "availableMemoryBytes": available_memory_bytes,
        "freeDiskBytes": detect_free_disk_bytes(),
        "gpu": gpu_name, "gpuMemoryBytes": gpu_memory_bytes, "unifiedMemory": unified_memory
    })
}

fn detect_cpu_model() -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Ok(raw) = fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if matches!(k.trim(), "model name" | "Hardware" | "Processor") && !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(out) = Command::new("sysctl").args(["-n", "machdep.cpu.brand_string"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() { return Some(s); }
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(s) = env_non_empty("PROCESSOR_IDENTIFIER") { return Some(s); }
    Some(format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))
}

fn detect_memory_bytes() -> (Option<u64>, Option<u64>) {
    #[cfg(target_os = "linux")]
    if let Ok(raw) = fs::read_to_string("/proc/meminfo") {
        let parse = |prefix: &str| raw.lines().find_map(|l| l.strip_prefix(prefix)?.split_whitespace().next()?.parse::<u64>().ok()).map(|k| k.saturating_mul(1024));
        return (parse("MemTotal:"), parse("MemAvailable:"));
    }
    #[cfg(target_os = "macos")]
    {
        let total = Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
        return (total, total);
    }
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32, dw_memory_load: u32, ull_total_phys: u64, ull_avail_phys: u64,
            ull_total_page_file: u64, ull_avail_page_file: u64, ull_total_virtual: u64,
            ull_avail_virtual: u64, ull_avail_extended_virtual: u64,
        }
        extern "system" { fn GlobalMemoryStatusEx(lpBuffer: *mut MemoryStatusEx) -> i32; }
        let mut s = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32, dw_memory_load: 0, ull_total_phys: 0, ull_avail_phys: 0,
            ull_total_page_file: 0, ull_avail_page_file: 0, ull_total_virtual: 0, ull_avail_virtual: 0, ull_avail_extended_virtual: 0,
        };
        if unsafe { GlobalMemoryStatusEx(&mut s) } != 0 && s.ull_total_phys > 0 {
            return (Some(s.ull_total_phys), Some(s.ull_avail_phys));
        }
    }
    #[allow(unreachable_code)]
    (None, None)
}

fn detect_free_disk_bytes() -> Option<u64> {
    #[cfg(unix)]
    {
        let out = Command::new("df").args(["-P", "-k", "."]).env("LC_ALL", "C").output().ok()?;
        if !out.status.success() { return None; }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let cols: Vec<&str> = stdout.lines().skip(1).find(|l| !l.trim().is_empty())?.split_whitespace().collect();
        return cols.get(3)?.parse::<u64>().ok().map(|k| k.saturating_mul(1024));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        extern "system" { fn GetDiskFreeSpaceExW(d: *const u16, a: *mut u64, t: *mut u64, f: *mut u64) -> i32; }
        let wide: Vec<u16> = std::env::current_dir().ok()?.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) } != 0 { return Some(avail); }
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hide_console_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(CREATE_NO_WINDOW); }
    cmd
}

fn detect_gpu(total_memory_bytes: Option<u64>) -> (Option<String>, Option<u64>, bool) {
    if let Ok(out) = hide_console_window(&mut Command::new("nvidia-smi"))
        .args(["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]).output()
    {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().find(|l| !l.trim().is_empty()) {
                let mut parts = first.split(',');
                let name = parts.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let vram_mib = parts.next().and_then(|s| s.trim().parse::<u64>().ok());
                if name.is_some() { return (name, vram_mib.map(|m| m.saturating_mul(1024 * 1024)), false); }
            }
        }
    }
    if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" {
        return (Some("Apple Silicon GPU".into()), total_memory_bytes, true);
    }
    (None, None, false)
}

#[cfg(windows)]
fn windows_executable_extensions() -> Vec<String> {
    let mut exts: Vec<String> = ["exe", "com", "cmd", "bat"].into_iter().map(String::from).collect();
    if let Some(pathext) = std::env::var_os("PATHEXT") {
        for raw in pathext.to_string_lossy().split(';') {
            let lower = raw.trim().trim_start_matches('.').to_ascii_lowercase();
            if !lower.is_empty() && !exts.contains(&lower) { exts.push(lower); }
        }
    }
    exts
}

#[cfg(windows)]
fn resolve_windows_executable_candidate(base: &Path, exts: &[String]) -> Option<PathBuf> {
    if let Some(ext) = base.extension().and_then(|e| e.to_str()) {
        if exts.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
            return is_executable_file(base).then(|| base.to_path_buf());
        }
    }
    exts.iter().find_map(|ext| {
        let mut with_ext = std::ffi::OsString::from(base.as_os_str());
        with_ext.push(".");
        with_ext.push(ext);
        let c = PathBuf::from(with_ext);
        is_executable_file(&c).then_some(c)
    })
}

pub fn unwrap_windows_npm_cmd_shim(bin_path: &Path) -> Option<(PathBuf, PathBuf)> {
    let ext = bin_path.extension().and_then(|e| e.to_str())?;
    if !ext.eq_ignore_ascii_case("cmd") && !ext.eq_ignore_ascii_case("bat") { return None; }
    let meta = fs::metadata(bin_path).ok()?;
    if !meta.is_file() || meta.len() > 8192 { return None; }
    let parent = bin_path.parent()?;
    let content = fs::read_to_string(bin_path).ok()?;
    let script_js = content.split('"').enumerate().filter(|(i, _)| i % 2 == 1).find_map(|(_, chunk)| {
        let lower = chunk.to_ascii_lowercase();
        if !(lower.ends_with(".js") || lower.ends_with(".cjs") || lower.ends_with(".mjs")) { return None; }
        let rel = (lower.starts_with("%dp0%") || lower.starts_with("%~dp0")).then(|| chunk[5..].trim_start_matches(['\\', '/']))?;
        if rel.is_empty() { return None; }
        let mut cand = parent.to_path_buf();
        for part in rel.split(['\\', '/']).filter(|p| !p.is_empty()) { cand.push(part); }
        cand.is_file().then_some(cand)
    })?;
    let sibling_node = parent.join(if cfg!(windows) { "node.exe" } else { "node" });
    let node_exe = if is_executable_file(&sibling_node) { sibling_node } else { find_binary_on_path("node")? };
    Some((node_exe, script_js))
}

pub fn find_binary_on_path(binary: &str) -> Option<PathBuf> {
    let trimmed = binary.trim();
    if trimmed.is_empty() { return None; }
    #[cfg(windows)]
    let win_exts = windows_executable_extensions();
    let candidate = Path::new(trimmed);
    if candidate.components().count() > 1 {
        #[cfg(windows)] { return resolve_windows_executable_candidate(candidate, &win_exts); }
        #[cfg(not(windows))] { return is_executable_file(candidate).then(|| candidate.to_path_buf()); }
    }
    let mut search_dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    #[cfg(unix)]
    {
        if let Some(home) = nola_tools::RuntimeManager::real_user_home() {
            for rel in [
                ".local/bin", ".gemini/antigravity-cli/bin", ".antigravity/antigravity/bin",
                ".claude/local", ".opencode/bin",
                ".cursor/bin", ".kimi/bin", ".copilot/bin", ".goose/bin",
                ".npm-global/bin", ".bun/bin", ".cargo/bin", "go/bin", ".volta/bin",
                ".asdf/shims", ".mise/shims", ".local/share/mise/shims",
                ".fnm/aliases/default/bin", "Library/pnpm", ".local/share/pnpm", "bin",
            ] { search_dirs.push(home.join(rel)); }
            if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
                let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).filter(|p| p.is_dir()).collect();
                versions.sort();
                versions.reverse();
                search_dirs.extend(versions);
            }
        }
        for d in ["/opt/homebrew/bin", "/usr/local/bin", "/Applications/Antigravity.app/Contents/Resources/app/bin"] {
            search_dirs.push(PathBuf::from(d));
        }
    }
    #[cfg(windows)]
    {
        for (env_k, rels) in [
            ("APPDATA", &["npm"][..]),
            ("LOCALAPPDATA", &["pnpm", r"Volta\bin", r"Microsoft\WinGet\Links", r"Programs\Antigravity\bin"]),
            ("USERPROFILE", &[r".local\bin", r".cargo\bin", r".bun\bin", r".claude\local", r".opencode\bin", r".gemini\antigravity-cli\bin", r".cursor\bin", r".kimi\bin", r".copilot\bin", r".goose\bin", r"scoop\shims", r"AppData\Roaming\npm"]),
        ] {
            if let Some(base) = std::env::var_os(env_k).filter(|v| !v.is_empty()).map(PathBuf::from) {
                for r in rels { search_dirs.push(base.join(r)); }
            }
        }
        search_dirs.extend([PathBuf::from(r"C:\Program Files\nodejs"), PathBuf::from(r"C:\Program Files\Git\cmd")]);
    }
    for dir in search_dirs {
        let direct = dir.join(trimmed);
        #[cfg(windows)] if let Some(found) = resolve_windows_executable_candidate(&direct, &win_exts) { return Some(found); }
        #[cfg(not(windows))] if is_executable_file(&direct) { return Some(direct); }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    if !meta.is_file() { return false; }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; meta.permissions().mode() & 0o111 != 0 }
    #[cfg(not(unix))] { true }
}

pub fn managed_engine_runtime_dir(engine: &str) -> PathBuf {
    let lower = engine.trim().to_ascii_lowercase();
    let norm = canonical_managed_engine(&lower).unwrap_or(&lower);
    let root = env_non_empty("NOLA_RUNTIMES_DIR").map(PathBuf::from)
        .or_else(|| env_non_empty("NOLA_HOME").map(|h| PathBuf::from(h).join("runtimes")))
        .or_else(|| std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".nola/runtimes")))
        .unwrap_or_else(|| PathBuf::from(".nola/runtimes"));
    root.join(norm)
}

fn find_managed_engine_binary(canonical_engine: &str) -> Option<PathBuf> {
    let dir = managed_engine_runtime_dir(canonical_engine);
    if !dir.is_dir() { return None; }
    let bin_name = match canonical_engine {
        "llama.cpp" => if cfg!(windows) { "llama-server.exe" } else { "llama-server" },
        "vllm" => {
            let b = dir.join("venv").join(if cfg!(windows) { "Scripts/vllm.exe" } else { "bin/vllm" });
            return is_executable_file(&b).then_some(b);
        }
        "mlx" => { let b = dir.join("venv/bin/mlx_lm.server"); return is_executable_file(&b).then_some(b); }
        _ => return None,
    };
    for cand in [dir.join(bin_name), dir.join("bin").join(bin_name), dir.join("build/bin").join(bin_name)] {
        if is_executable_file(&cand) { return Some(cand); }
    }
    fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).find_map(|sub| {
        [sub.join(bin_name), sub.join("bin").join(bin_name)].into_iter().find(|c| is_executable_file(c))
    })
}

struct EngineSpec {
    canonical: &'static str,
    env_var: &'static str,
    bins: &'static [&'static str],
    guide_url: Option<&'static str>,
    default_backend: &'static str,
}

const ENGINE_SPECS: &[EngineSpec] = &[
    EngineSpec { canonical: "llama.cpp", env_var: "NOLA_LLAMA_SERVER", bins: &["llama-server"], guide_url: Some("https://github.com/ggml-org/llama.cpp"), default_backend: "cpu" },
    EngineSpec { canonical: "ollama", env_var: "NOLA_OLLAMA_BIN", bins: &["ollama"], guide_url: None, default_backend: "ollama" },
    EngineSpec { canonical: "vllm", env_var: "NOLA_VLLM_BIN", bins: &["vllm"], guide_url: Some("https://docs.vllm.ai/en/latest/getting_started/installation.html"), default_backend: "cuda" },
    EngineSpec { canonical: "mlx", env_var: "NOLA_MLX_SERVER", bins: &["mlx_lm.server"], guide_url: None, default_backend: "metal" },
    EngineSpec { canonical: "lmstudio", env_var: "NOLA_LMSTUDIO_BIN", bins: &["lms"], guide_url: Some("https://lmstudio.ai/download"), default_backend: "lmstudio" },
];

fn lookup_engine_spec(engine: &str) -> Option<&'static EngineSpec> {
    let key = match engine.trim().to_ascii_lowercase().as_str() {
        "llama.cpp" | "llama-server" | "llama" => "llama.cpp",
        "ollama" => "ollama",
        "vllm" => "vllm",
        "mlx" | "mlx_lm" | "mlx_lm.server" => "mlx",
        "lmstudio" | "lm-studio" | "lm_studio" | "lms" => "lmstudio",
        _ => return None,
    };
    ENGINE_SPECS.iter().find(|s| s.canonical == key)
}

pub fn probe_engine_status(engine: &str) -> Value {
    let spec = lookup_engine_spec(engine);
    let canonical_engine = spec.map_or(engine.trim(), |s| s.canonical);
    let env_override = spec.and_then(|s| std::env::var(s.env_var).ok());
    let bin_candidates: &[&str] = spec.map_or(&[], |s| s.bins);
    let guide_url = spec.and_then(|s| s.guide_url);
    let default_backend = if canonical_engine == "llama.cpp" {
        if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" { "metal" }
        else if std::env::consts::OS == "windows" {
            let (has_nv, has_amd) = detect_gpu_vendor_flags(&probe_hardware());
            if has_nv { "cuda" } else if has_amd { "vulkan" } else { "cpu" }
        } else { "cpu" }
    } else { spec.map_or("unknown", |s| s.default_backend) };

    let managed_dir = managed_engine_runtime_dir(canonical_engine);
    let binary_path = env_override.as_deref().map(str::trim).filter(|s| !s.is_empty()).and_then(find_binary_on_path)
        .or_else(|| find_managed_engine_binary(canonical_engine))
        .or_else(|| bin_candidates.iter().find_map(|c| find_binary_on_path(c)));
    let managed_installed = binary_path.as_ref().is_some_and(|p| p.starts_with(&managed_dir));
    let runtime_dir = matches!(canonical_engine, "llama.cpp" | "vllm" | "mlx").then(|| managed_dir.display().to_string());
    let llama_variants = if canonical_engine == "llama.cpp" { available_llama_cpp_variants() } else { Vec::new() };
    let llama_meta = (canonical_engine == "llama.cpp").then(|| read_managed_runtime_meta("llama.cpp")).flatten();

    let (mut lmstudio_endpoint, mut lmstudio_reachable) = (None, false);
    if canonical_engine == "lmstudio" {
        let ep = env_non_empty("NOLA_LMSTUDIO_ENDPOINT").map(|s| s.trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty()).unwrap_or_else(|| "http://127.0.0.1:1234/v1".into());
        if let Some(parsed) = Url::parse(&format!("{ep}/models")).ok().filter(is_loopback_parsed_url) {
            lmstudio_reachable = reqwest::blocking::Client::builder().timeout(Duration::from_millis(400)).no_proxy()
                .redirect(reqwest::redirect::Policy::none()).build().and_then(|c| c.get(parsed).send()).is_ok_and(|r| r.status().is_success());
        }
        lmstudio_endpoint = Some(ep);
    }

    let ready = binary_path.is_some() || lmstudio_reachable;
    let backend = if canonical_engine == "llama.cpp" {
        env_non_empty("NOLA_LLAMA_BACKEND").or_else(|| llama_meta.as_ref().map(|m| m.backend.clone())).unwrap_or_else(|| default_backend.to_string())
    } else { default_backend.to_string() };
    let has_py = ["uv", "python3", "python", "pip3", "pip"].iter().any(|b| find_binary_on_path(b).is_some());
    let (can_install, not_ready_reason) = match canonical_engine {
        "llama.cpp" => (!llama_variants.is_empty(), if !llama_variants.is_empty() { "installable" } else { "manual" }),
        "ollama" if cfg!(target_os = "macos") => if find_binary_on_path("brew").is_some() { (true, "installable") } else { (false, "homebrew_missing") },
        "ollama" if cfg!(target_os = "windows") => if find_binary_on_path("winget").is_some() { (true, "installable") } else { (false, "manual") },
        "ollama" => (true, "installable"),
        "vllm" if !cfg!(target_os = "windows") => (has_py, if has_py { "installable" } else { "manual" }),
        "mlx" if cfg!(all(target_os = "macos", target_arch = "aarch64")) => (has_py, if has_py { "installable" } else { "manual" }),
        "lmstudio" => (false, "manual"),
        _ => (false, "unsupported"),
    };
    let message = match &binary_path {
        Some(p) => format!("{canonical_engine} ready at {}", p.display()),
        None if lmstudio_reachable => format!("lmstudio server reachable at {}", lmstudio_endpoint.as_deref().unwrap_or("http://127.0.0.1:1234/v1")),
        None if bin_candidates.is_empty() => format!("unsupported local model engine '{engine}'"),
        None => format!("{canonical_engine} binary ({}) not found on PATH", bin_candidates.join(" / ")),
    };
    let reason = if ready { "ready" }
        else if bin_candidates.is_empty() { "unsupported" }
        else if env_override.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) { "invalid_override" }
        else if canonical_engine == "lmstudio" { "not_running" }
        else { not_ready_reason };

    let mut status = json!({
        "engine": canonical_engine, "ready": ready, "binaryPath": binary_path.map(|p| p.display().to_string()),
        "runtimeDir": runtime_dir, "managed": managed_installed, "endpoint": lmstudio_endpoint,
        "serverReachable": lmstudio_reachable, "backend": backend, "canInstall": can_install,
        "guideUrl": guide_url, "reason": reason, "message": message
    });
    if canonical_engine == "llama.cpp" {
        if let Some(obj) = status.as_object_mut() {
            let recommended = llama_variants.iter().find(|v| v.recommended).or_else(|| llama_variants.first()).map(|v| v.id.clone());
            obj.insert("availableVariants".into(), serde_json::to_value(&llama_variants).unwrap_or_else(|_| json!([])));
            obj.insert("recommendedVariant".into(), json!(recommended));
            obj.insert("installedVariant".into(), json!(llama_meta.as_ref().map(|m| m.variant.clone())));
            obj.insert("releaseTag".into(), json!(llama_cpp_release_tag()));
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
    /// The window this process was launched with. Saved settings can move on
    /// while it runs, but the server keeps this limit until it restarts.
    context_window: Option<u64>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
}

fn launched_context_window(args: &[String]) -> Option<u64> {
    const FLAGS: [&str; 3] = ["--ctx-size", "-c", "--max-model-len"];
    args.iter().enumerate().rev().find_map(|(i, arg)| match arg.split_once('=') {
        Some((flag, value)) if FLAGS.contains(&flag) => value.parse().ok(),
        None if FLAGS.contains(&arg.as_str()) => args.get(i + 1)?.parse().ok(),
        _ => None,
    }).filter(|&n| n > 0)
}

impl RunningLocalModel {
    fn kill_and_wait(&mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            if pid > 0 {
                unsafe { libc::kill(-pid, libc::SIGKILL); }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
    fn recent_stderr_lines(&self) -> Vec<String> { self.stderr_tail.lock().map(|q| q.iter().cloned().collect()).unwrap_or_default() }
    fn recent_stderr_summary(&self) -> String { self.recent_stderr_lines().join("\n") }
    fn to_json(&self) -> Value {
        let recent_stderr = self.recent_stderr_lines();
        let mut out = json!({
            "id": self.id, "engine": self.engine, "model": self.model, "port": self.port,
            "endpoint": self.endpoint, "pid": self.child.id(), "binaryPath": self.binary_path, "startedAtMs": self.started_at_ms
        });
        if !recent_stderr.is_empty() { out["recentStderr"] = json!(recent_stderr); }
        if let Some(window) = self.context_window { out["context_window"] = json!(window); }
        out
    }
}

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
                    "--flash-attn" | "-fa" => { if flags.peek().is_some_and(|n| matches!(n.as_str(), "on" | "off" | "auto")) { let _ = flags.next(); } }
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
                if !(flag == "--max-model-len" && flags.next().is_some_and(|v| v.parse::<u64>().is_ok())) { return false; }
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
        let Some(lsof) = ["/usr/sbin/lsof", "/usr/bin/lsof", "/sbin/lsof"].into_iter().find(|p| Path::new(p).is_file()) else { return false };
        return Command::new(lsof)
            .args(["-nP", "-a", "-p", &pid.to_string(), &format!("-iTCP@127.0.0.1:{port}"), "-sTCP:LISTEN", "-Fp"])
            .output()
            .is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).lines().any(|p| p == format!("p{pid}")));
    }
    #[cfg(windows)]
    {
        let Some(root) = std::env::var_os("SystemRoot") else { return false };
        return hide_console_window(&mut Command::new(Path::new(&root).join("System32/netstat.exe")))
            .args(["-ano", "-p", "tcp"]).output()
            .is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).lines().any(|line| {
                let f: Vec<_> = line.split_whitespace().collect();
                f.len() == 5 && f[0] == "TCP" && f[1] == format!("127.0.0.1:{port}") && f[3] == "LISTENING" && f[4] == pid.to_string()
            }));
    }
    #[cfg(not(any(unix, windows)))] { false }
}

impl Default for LocalModelProcessManager { fn default() -> Self { Self::new() } }

const MAX_MODEL_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024 * 1024;

fn effective_model_download_cap(expected_bytes: Option<u64>) -> u64 {
    expected_bytes.filter(|&b| b > 0).map_or(MAX_MODEL_DOWNLOAD_BYTES, |b| b.min(MAX_MODEL_DOWNLOAD_BYTES))
}

fn validate_local_model_extra_args(extra_args: &[String]) -> Result<(), String> {
    for raw in extra_args {
        let arg = raw.trim();
        let blocked = matches!(arg, "--host" | "-H" | "--port" | "-p")
            || arg.starts_with("--host=") || arg.starts_with("-H=") || arg.starts_with("--port=") || arg.starts_with("-p=")
            || (arg.len() > 2 && arg.starts_with("-H"))
            || (arg.len() > 2 && arg.starts_with("-p") && arg[2..].chars().all(|c| c.is_ascii_digit()));
        if blocked { return Err(format!("extra_args cannot override loopback host/port flag '{arg}'")); }
    }
    Ok(())
}

impl LocalModelProcessManager {
    pub fn new() -> Self { Self { processes: Mutex::new(BTreeMap::new()), last_exit_stderr: Mutex::new(BTreeMap::new()) } }
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<LocalModelProcessManager> = OnceLock::new();
        GLOBAL.get_or_init(LocalModelProcessManager::new)
    }

    /// Whether sensitive memories and sources that stay on this device may go to this model.
    pub fn may_receive_private_data(route: &nola_types::ModelRouteConfig) -> bool {
        route.data_tier.map_or_else(|| Self::verifies_local_route(route), |tier| tier == nola_types::DataTrustTier::LocalTrusted)
    }

    fn verifies_local_route(route: &nola_types::ModelRouteConfig) -> bool {
        if !matches!(route.protocol, nola_types::ModelProtocol::OpenAiChat | nola_types::ModelProtocol::OpenAiResponses) { return false; }
        let Ok(url) = Url::parse(&route.endpoint) else { return false };
        if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
            || url.query().is_some() || !url.username().is_empty() || url.password().is_some() { return false; }
        let Some(port) = url.port_or_known_default() else { return false };
        let Ok(mut processes) = Self::global().processes.lock() else { return false };
        processes.values_mut().any(|e| e.port == port && e.local_inference && matches!(e.child.try_wait(), Ok(None)) && owns_loopback_listener(e.child.id(), port))
    }

    pub fn llama_server_args_from_parameters(params: &Value, existing_args: &[String]) -> Vec<String> {
        let Some(obj) = params.as_object() else { return Vec::new() };
        let has_flag = |names: &[&str]| existing_args.iter().any(|arg| names.iter().any(|f| arg == f || arg.starts_with(&format!("{f}="))));
        let mut out = Vec::new();
        for &(flags, keys, pos_only) in &[
            (&["--ctx-size", "-c"][..], &["contextTokens", "context_tokens", "ctxSize"][..], true),
            (&["--n-gpu-layers", "--gpu-layers", "-ngl"], &["gpuLayers", "gpu_layers"], false),
            (&["--threads", "-t"], &["threads"], true),
            (&["--batch-size", "-b"], &["batchSize", "batch_size"], true),
        ] {
            if has_flag(flags) { continue; }
            if let Some(s) = keys.iter().find_map(|k| obj.get(*k)).and_then(|v| {
                if pos_only { v.as_u64().filter(|&n| n > 0).map(|n| n.to_string()) }
                else { v.as_i64().filter(|&n| n >= 0).map(|n| n.to_string()) }
            }) {
                out.extend([flags[0].to_string(), s]);
            }
        }
        if !has_flag(&["--flash-attn", "-fa"]) && Args(params).bool_any(&["flashAttention", "flash_attention"], false) {
            out.extend(["--flash-attn".into(), "on".into()]);
        }
        out
    }

    pub fn start_local_model(&self, id: &str, engine: &str, model_path: &str, port: u16, extra_args: &[String]) -> Result<Value, String> {
        validate_local_model_extra_args(extra_args)?;
        let status = probe_engine_status(engine);
        let ready = status["ready"].as_bool().unwrap_or(false);
        let Some(binary_path) = status["binaryPath"].as_str().map(ToString::to_string) else {
            return Err(status["message"].as_str().unwrap_or("local model engine binary not found").to_string());
        };
        if !ready { return Err(format!("local model engine '{engine}' is not ready")); }
        let model_trimmed = model_path.trim();
        if model_trimmed.is_empty() { return Err("model_path must not be empty".into()); }
        let canonical_engine = status["engine"].as_str().unwrap_or(engine);
        let effective_port = if port == 0 { 8081 } else { port };
        let entry_id = if id.trim().is_empty() { new_id() } else { id.trim().to_string() };

        let mut guard = self.processes.lock().map_err(|_| "process manager lock poisoned".to_string())?;
        guard.retain(|_, e| !matches!(e.child.try_wait(), Ok(Some(_))));
        if let Some(mut old) = guard.remove(&entry_id) { old.kill_and_wait(); }
        if let Some(conflict) = guard.values().find(|e| e.port == effective_port) {
            return Err(format!("port {effective_port} is already held by running local model '{}'", conflict.id));
        }

        let port_str = effective_port.to_string();
        let mut cmd = Command::new(&binary_path);
        hide_console_window(&mut cmd);
        match canonical_engine {
            "llama.cpp" | "mlx" => { cmd.args(["--model", model_trimmed, "--host", "127.0.0.1", "--port", &port_str]); }
            "vllm" => { cmd.args(["serve", model_trimmed, "--host", "127.0.0.1", "--port", &port_str]); }
            "ollama" => { cmd.env("OLLAMA_HOST", format!("127.0.0.1:{effective_port}")).arg("serve"); }
            "lmstudio" => { cmd.args(["server", "start", "--port", &port_str]); }
            other => return Err(format!("cannot spawn unsupported local engine '{other}'")),
        }
        cmd.args(extra_args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            unsafe { cmd.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM); Ok(()) }); }
        }
        let mut child = cmd.spawn().map_err(|e| format!("failed to spawn '{binary_path}': {e}"))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOCAL_MODEL_STDERR_LINES)));
        if let Some(stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            let thread_suffix: String = entry_id.chars().take(8).collect();
            let _ = std::thread::Builder::new().name(format!("nola-local-stderr-{thread_suffix}")).spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let trimmed = line.trim_end();
                    if !trimmed.is_empty() {
                        if let Ok(mut q) = tail_ref.lock() {
                            if q.len() >= MAX_LOCAL_MODEL_STDERR_LINES { q.pop_front(); }
                            q.push_back(trimmed.chars().take(512).collect());
                        }
                    }
                }
            });
        }
        if let Ok(mut exited) = self.last_exit_stderr.lock() { exited.remove(&entry_id); }
        let entry = RunningLocalModel {
            id: entry_id.clone(), engine: canonical_engine.to_string(), model: model_trimmed.to_string(),
            port: effective_port, endpoint: format!("http://127.0.0.1:{effective_port}"), binary_path,
            started_at_ms: now_ms(), child,
            local_inference: local_inference_launch(canonical_engine, Path::new(model_trimmed), extra_args),
            context_window: launched_context_window(extra_args), stderr_tail,
        };
        let out = entry.to_json();
        guard.insert(entry_id, entry);
        Ok(out)
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.processes.lock() {
            for (_, mut p) in std::mem::take(&mut *guard) { p.kill_and_wait(); }
        }
    }

    pub fn stop_local_model(&self, id: &str) -> Result<Value, String> {
        let mut guard = self.processes.lock().map_err(|_| "process manager lock poisoned".to_string())?;
        if let Some(mut p) = guard.remove(id) {
            p.kill_and_wait();
            Ok(json!({"id": id, "stopped": true, "engine": p.engine, "port": p.port}))
        } else {
            Ok(json!({"id": id, "stopped": false}))
        }
    }

    pub fn wait_for_served_model(&self, id: &str, preferred: &str, timeout: Duration) -> Result<(String, String), String> {
        let with_stderr = |base: &str, tail: String| if tail.trim().is_empty() { base.to_owned() } else { format!("{base}\nstderr:\n{}", tail.trim()) };
        let process = || {
            let mut entries = self.processes.lock().map_err(|_| "process manager lock poisoned".to_string())?;
            let Some(entry) = entries.get_mut(id) else {
                let cached = self.last_exit_stderr.lock().ok().and_then(|m| m.get(id).cloned()).unwrap_or_default();
                return Err(with_stderr("local_model_not_running", cached));
            };
            if let Some(status) = entry.child.try_wait().map_err(|e| e.to_string())? {
                let tail = entry.recent_stderr_summary();
                if !tail.is_empty() { if let Ok(mut ex) = self.last_exit_stderr.lock() { ex.insert(id.to_string(), tail.clone()); } }
                let msg = status.code().map_or_else(|| "local_model_stopped (terminated by signal)".into(), |c| format!("local_model_stopped (exit code {c})"));
                return Err(with_stderr(&msg, tail));
            }
            Ok((entry.child.id(), entry.endpoint.clone()))
        };
        let (pid, endpoint) = process()?;
        let base = format!("{endpoint}/v1");
        let client = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2)).build().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + timeout;
        loop {
            if process()?.0 != pid { return Err("local_model_stopped".into()); }
            if let Ok(resp) = client.get(format!("{base}/models")).send().and_then(|r| r.error_for_status()) {
                if let Some(catalog) = read_bounded_body(resp, MAX_PROBE_BODY_BYTES).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                    let models: Vec<&str> = catalog["data"].as_array().into_iter().flatten()
                        .filter_map(|i| i["id"].as_str()).filter(|n| !n.is_empty()).collect();
                    if let Some(name) = models.iter().find(|n| **n == preferred).or_else(|| (models.len() == 1).then(|| &models[0])) {
                        if process()?.0 == pid { return Ok((base, (*name).to_owned())); }
                    }
                }
            }
            if Instant::now() >= deadline {
                let tail = self.processes.lock().ok().and_then(|m| m.get(id).map(RunningLocalModel::recent_stderr_summary)).unwrap_or_default();
                return Err(with_stderr("local_model_not_ready", tail));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn list_running_models(&self) -> Vec<Value> {
        let Ok(mut guard) = self.processes.lock() else { return Vec::new() };
        let mut exited_logs = Vec::new();
        guard.retain(|id, e| {
            if matches!(e.child.try_wait(), Ok(Some(_))) {
                let tail = e.recent_stderr_summary();
                if !tail.is_empty() { exited_logs.push((id.clone(), tail)); }
                false
            } else { true }
        });
        if !exited_logs.is_empty() {
            if let Ok(mut ex) = self.last_exit_stderr.lock() { ex.extend(exited_logs); }
        }
        guard.values().map(RunningLocalModel::to_json).collect()
    }
}

impl Drop for LocalModelProcessManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Recommend open-weight local models fitted to the probed hardware memory budget.
/// Returns `{hardware, candidates, recommendationSource}` matching `LocalModelSearch.svelte`.
pub fn recommend_local_models(hardware: &Value) -> Value {
    recommend_local_models_for_source(hardware, "huggingface")
}

fn build_catalog_candidate(
    engine: &str, catalog_source: &str, revision: &str, device: &str, repo: &str,
    variant: &str, quantized: bool, dl_bytes: u64, est_mem: u64, native_ctx: u64, files: Vec<Value>,
) -> Value {
    let eff_ctx = effective_default_local_context(u32::try_from(native_ctx).ok());
    let limit_reason = if eff_ctx >= DEFAULT_LOCAL_CONTEXT_TOKENS { "target_met" } else { "native_limit" };
    json!({
        "repository": repo, "revision": revision, "source": catalog_source, "variant": variant,
        "quantized": quantized, "downloadBytes": dl_bytes, "estimatedMemoryBytes": est_mem,
        "contextTokens": eff_ctx, "nativeContextTokens": native_ctx, "contextLimitReason": limit_reason,
        "plan": {"engine": engine, "repository": repo, "source": catalog_source, "variant": variant, "quantized": quantized, "device": device, "files": files}
    })
}

fn catalog_source_and_revision(source: &str) -> (&'static str, &'static str) {
    if source.eq_ignore_ascii_case("modelscope") { ("modelscope", "master") } else { ("huggingface", "main") }
}

pub fn recommend_local_models_for_source(hardware: &Value, source: &str) -> Value {
    let unified = hardware["unifiedMemory"].as_bool().unwrap_or(false);
    let uses_accelerator = hardware["llamaBackend"].as_str() != Some("cpu");
    let gpu_bytes = hardware["gpuMemoryBytes"].as_u64().filter(|&n| uses_accelerator && n > 0);
    let budget_bytes = gpu_bytes
        .filter(|_| !unified)
        .or_else(|| hardware["memoryBytes"].as_u64())
        .unwrap_or(8 * 1024 * 1024 * 1024);
    let device = if unified && uses_accelerator { "unified" } else if gpu_bytes.is_some() { "gpu" } else { "cpu" };
    let (catalog_source, revision) = catalog_source_and_revision(source);

    let small = ("ggml-org/Qwen3.5-0.8B-GGUF", "Qwen3.5-0.8B-Q4_0.gguf", 563_036_064u64, Some("57d1997790d1744fba5b40a7317df71ea5e2acee28c47e78f0cce39c0703f8cf"), 1_800_000_000u64, 262_144u64);
    let catalog: [(&str, &str, u64, Option<&str>, u64, u64); 6] = if catalog_source == "modelscope" {
        [
            small,
            ("unsloth/Qwen3.5-4B-GGUF", "Qwen3.5-4B-Q4_K_M.gguf", 2_740_937_888, Some("00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4"), 5_500_000_000, 262_144),
            ("unsloth/Qwen3.5-9B-GGUF", "Qwen3.5-9B-Q4_K_M.gguf", 5_680_522_464, Some("03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8"), 10_000_000_000, 262_144),
            ("unsloth/Qwen3.8-27B-GGUF", "Qwen3.8-27B-Q4_K_M.gguf", 16_700_000_000, None, 22_000_000_000, 262_144),
            ("unsloth/Qwen4-35B-A3B-GGUF", "Qwen4-35B-A3B-UD-Q4_K_M.gguf", 36_000_000_000, None, 44_000_000_000, 1_000_000),
            ("unsloth/Qwen3.8-Flash-Next-GGUF", "Qwen3.8-Flash-Next-Q4_K_M.gguf", 119_600_000_000, None, 136_000_000_000, 262_144),
        ]
    } else {
        [
            small,
            ("ggml-org/Qwen3.5-4B-GGUF", "Qwen3.5-4B-Q4_K_M.gguf", 3_032_091_584, Some("217002fa8008ef4fc6d548353a3aebef055a96e6ff8e0e2c0953ef8254a89c14"), 5_800_000_000, 262_144),
            ("bartowski/Qwen_Qwen3.5-9B-GGUF", "Qwen_Qwen3.5-9B-Q4_K_M.gguf", 6_169_341_984, Some("d784ce9eda1a5a7b51e8f705a9e6310844bf4f173654d115823c775fdea56d43"), 10_500_000_000, 262_144),
            ("unsloth/Qwen3.8-27B-GGUF", "Qwen3.8-27B-Q4_K_M.gguf", 16_700_000_000, None, 22_000_000_000, 262_144),
            ("ggml-org/Qwen4-35B-A3B-GGUF", "Qwen4-35B-A3B-Q4_K_M.gguf", 36_000_000_000, None, 44_000_000_000, 1_000_000),
            ("unsloth/Qwen3.8-Flash-Next-GGUF", "Qwen3.8-Flash-Next-Q4_K_M.gguf", 119_600_000_000, None, 136_000_000_000, 262_144),
        ]
    };
    let max_fit = (budget_bytes as f64 * 0.85) as u64;
    let free_disk = hardware["freeDiskBytes"].as_u64();
    let mut candidates: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, dl, _, mem, _)| *mem <= max_fit && free_disk.is_none_or(|f| f >= *dl))
        .map(|&(repo, variant, dl, sha256, mem, ctx)| {
            let file_entry = match sha256 {
                Some(digest) => json!({ "path": variant, "bytes": dl, "sha256": digest }),
                None => json!({ "path": variant, "bytes": dl }),
            };
            build_catalog_candidate("llama.cpp", catalog_source, revision, device, repo, variant, true, dl, mem, ctx, vec![file_entry])
        })
        .collect();
    candidates.reverse();
    json!({ "hardware": hardware, "candidates": candidates, "recommendationSource": "catalog" })
}

/// Recommend modern open-weight models for independent vLLM serving (HuggingFace / ModelScope).
pub fn recommend_vllm_models_for_source(hardware: &Value, source: &str) -> Value {
    let unified = hardware["unifiedMemory"].as_bool().unwrap_or(false);
    let gpu_bytes = hardware["gpuMemoryBytes"].as_u64().filter(|&n| n > 0);
    let budget_bytes = (if unified { hardware["memoryBytes"].as_u64() } else { gpu_bytes.or_else(|| hardware["memoryBytes"].as_u64()) })
        .unwrap_or(16 * 1024 * 1024 * 1024);
    let device = if unified { "unified" } else if gpu_bytes.is_some() { "gpu" } else { "cpu" };
    let (catalog_source, revision) = catalog_source_and_revision(source);
    let catalog = [
        ("Qwen/Qwen3.5-4B-Instruct", "BF16", false, 8_200_000_000u64, 10_000_000_000u64, 262_144u64),
        ("Qwen/Qwen3.5-9B-Instruct", "BF16", false, 18_000_000_000, 21_000_000_000, 262_144),
        ("Qwen/Qwen3.8-27B-FP8", "FP8", true, 28_000_000_000, 32_000_000_000, 262_144),
        ("Qwen/Qwen4-35B-A3B", "MoE-FP8", true, 58_000_000_000, 64_000_000_000, 1_000_000),
        ("Qwen/Qwen3.8-Flash-Next", "MoE-FP8", true, 188_000_000_000, 200_000_000_000, 262_144),
    ];
    let max_fit = (budget_bytes as f64 * 0.90) as u64;
    let free_disk = hardware["freeDiskBytes"].as_u64();
    let mut candidates: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, _, dl, mem, _)| (*mem <= max_fit || *mem <= 10_000_000_000) && free_disk.is_none_or(|f| f >= *dl))
        .map(|&(repo, variant, quant, dl, mem, ctx)| {
            build_catalog_candidate("vllm", catalog_source, revision, device, repo, variant, quant, dl, mem, ctx, Vec::new())
        })
        .collect();
    candidates.reverse();
    json!({ "hardware": hardware, "candidates": candidates, "recommendationSource": "catalog" })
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
    metadata.get("siblings")?.as_array()?.iter().filter_map(|entry| {
        let path = entry.get("rfilename")?.as_str()?;
        let file = path.rsplit('/').next()?.to_ascii_lowercase();
        let parts: Vec<_> = file.trim_end_matches(".gguf").split('-').collect();
        let sharded = parts.windows(3).any(|s| s[1] == "of" && s[0].bytes().all(|c| c.is_ascii_digit()) && s[2].bytes().all(|c| c.is_ascii_digit()));
        if !file.ends_with(".gguf") || sharded
            || path.split('/').any(|s| s.is_empty() || s == "." || s == ".." || s.contains(['\\', '?', '#']) || s.chars().any(char::is_control))
            || ["mmproj", "imatrix", "mtp", "projector", "adapter", "draft"].iter().any(|s| file.contains(s))
        { return None; }
        let bytes = entry.pointer("/lfs/size").or_else(|| entry.get("size"))?.as_u64().filter(|&b| b > 0)?;
        let rank = if preferred.is_some_and(|n| n.eq_ignore_ascii_case(path)) { 0 }
            else if file.contains("ud-q4_k_xl") { 1 } else if file.contains("q4_k_m") { 2 } else { 3 };
        Some((rank, bytes, path.to_owned()))
    }).min().map(|(_, bytes, path)| (path, bytes))
}

pub fn resolve_hub_gguf_candidates_with_base(candidates: &[Value], mirror_base: Option<&str>) -> Vec<Value> {
    let base = resolve_hub_mirror_base(mirror_base);
    let Ok(base) = Url::parse(base.trim()) else { return vec![]; };
    let Some(client) = hub_metadata_client(&base) else { return vec![]; };
    let resolve = |item: &Value| -> Option<Value> {
        if item.get("offlineFallback").and_then(Value::as_bool) == Some(true) { return None; }
        let repo = item.get("repository")?.as_str()?;
        let (owner, name) = repo.split_once('/')?;
        if [owner, name].iter().any(|s| s.is_empty() || *s == "." || *s == ".." || s.contains('/')) {
            return None;
        }
        let mut url = base.clone();
        url.path_segments_mut().ok()?.pop_if_empty().extend(["api", "models", owner, name, "revision", "main"]);
        url.query_pairs_mut().append_pair("blobs", "true");
        let response = client.get(url).send().ok()?.error_for_status().ok()?;
        let buf = read_bounded_body(response, MAX_PROBE_BODY_BYTES)?;
        let metadata: Value = serde_json::from_slice(&buf).ok()?;
        if metadata.get("private").and_then(Value::as_bool) == Some(true)
            || metadata.get("gated").is_some_and(|v| !v.is_null() && v != &json!(false))
            || metadata.get("pipeline_tag").and_then(Value::as_str).is_some_and(|t| {
                !matches!(t, "text-generation" | "text2text-generation" | "image-text-to-text" | "any-to-any")
            })
        {
            return None;
        }
        let revision = metadata.get("sha")?.as_str()?;
        if revision.len() != 40 || !revision.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
        let (path, bytes) = standalone_gguf_variant(&metadata, item.get("variant").and_then(Value::as_str))?;
        let mut download = base.clone();
        download.path_segments_mut().ok()?.pop_if_empty().extend([owner, name, "resolve", revision]).extend(path.split('/'));
        let mut candidate = item.clone();
        candidate["revision"] = json!(revision);
        candidate["variant"] = json!(path);
        candidate["downloadBytes"] = json!(bytes);
        candidate["plan"] = json!({"url": download.as_str(), "expectedBytes": bytes, "files": [{"path": path, "bytes": bytes}]});
        Some(candidate)
    };
    let mut verified = Vec::new();
    for group in candidates.chunks(4) {
        std::thread::scope(|scope| {
            let requests: Vec<_> = group.iter().map(|item| scope.spawn(|| resolve(item))).collect();
            verified.extend(requests.into_iter().filter_map(|r| r.join().ok().flatten()));
        });
    }
    verified
}

/// Real HuggingFace / HF-mirror model search (`/api/models?search=...&limit=10`) with
/// graceful offline fallback to hardware-curated recommendations.
pub fn search_hub_models(query: &str, engine: &str, mirror_base: Option<&str>) -> Result<Vec<Value>, String> {
    let q = query.trim();
    let eng_norm = engine.trim().to_ascii_lowercase();
    let base_raw = resolve_hub_mirror_base(mirror_base);
    let base_trimmed = base_raw.trim_end_matches('/');
    let mut api_url = Url::parse(&format!("{base_trimmed}/api/models"))
        .map_err(|e| format!("invalid hub mirror base URL '{base_raw}': {e}"))?;
    let effective_query = if !q.is_empty() {
        q
    } else {
        match eng_norm.as_str() {
            "mlx" => "mlx",
            "llama.cpp" | "llama" | "lmstudio" => "gguf",
            _ => "qwen",
        }
    };
    api_url.query_pairs_mut().append_pair("search", effective_query).append_pair("limit", "10");
    if matches!(eng_norm.as_str(), "llama.cpp" | "llama" | "lmstudio") {
        api_url.query_pairs_mut().append_pair("filter", "gguf");
    }

    let live_res: Option<Vec<Value>> = (|| {
        let client = hub_metadata_client(&api_url)?;
        let resp = client.get(api_url.clone()).send().ok()?;
        if !resp.status().is_success() { return None; }
        let mut buf = Vec::new();
        resp.take(MAX_PROBE_BODY_BYTES).read_to_end(&mut buf).ok()?;
        let arr: Vec<Value> = serde_json::from_slice(&buf).ok()?;
        let mapped: Vec<Value> = arr.into_iter().take(10).filter_map(|item| {
            let repo_id = item.get("id").or_else(|| item.get("modelId")).and_then(Value::as_str)?.to_string();
            let tags: Vec<String> = item.get("tags").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|t| t.as_str().map(ToString::to_string)).take(12).collect())
                .unwrap_or_default();
            Some(json!({
                "id": repo_id, "repository": repo_id,
                "engine": if eng_norm.is_empty() { "llama.cpp" } else { eng_norm.as_str() },
                "downloads": item.get("downloads").and_then(Value::as_u64).unwrap_or(0),
                "likes": item.get("likes").and_then(Value::as_u64).unwrap_or(0),
                "tags": tags, "url": format!("{base_trimmed}/{repo_id}"),
                "source": "huggingface", "offlineFallback": false
            }))
        }).collect();
        (!mapped.is_empty()).then_some(mapped)
    })();

    if let Some(items) = live_res { return Ok(items); }

    let rec = recommend_local_models(&probe_hardware());
    let q_lower = q.to_ascii_lowercase();
    let all_candidates = rec.get("candidates").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut filtered: Vec<Value> = all_candidates.iter().filter(|c| {
        if q_lower.is_empty() { return true; }
        let hay = format!("{} {}", c["repository"].as_str().unwrap_or(""), c["variant"].as_str().unwrap_or("")).to_ascii_lowercase();
        q_lower.split_whitespace().any(|tok| hay.contains(tok))
    }).cloned().collect();
    if filtered.is_empty() { filtered = all_candidates; }
    Ok(filtered.into_iter().map(|mut c| {
        if let Some(obj) = c.as_object_mut() {
            obj.insert("source".into(), json!("curated_fallback"));
            obj.insert("offlineFallback".into(), json!(true));
            if !eng_norm.is_empty() { obj.insert("engine".into(), json!(eng_norm)); }
        }
        c
    }).collect())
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

fn default_download_engine() -> String { "llama.cpp".into() }
fn default_download_source() -> String { "huggingface".into() }

fn derive_download_repo_and_source(parsed: &Url, fallback_name: &str) -> (String, String) {
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let segs: Vec<&str> = parsed.path_segments().map(|s| s.filter(|seg| !seg.is_empty()).collect()).unwrap_or_default();
    if matches!(host.as_str(), "modelscope.cn" | "www.modelscope.cn") {
        let repo = if segs.len() >= 3 && segs[0].eq_ignore_ascii_case("models") { format!("{}/{}", segs[1], segs[2]) } else { fallback_name.to_string() };
        return (repo, "modelscope".into());
    }
    let repo = if matches!(host.as_str(), "huggingface.co" | "www.huggingface.co" | "hf-mirror.com") && segs.len() >= 2 {
        format!("{}/{}", segs[0], segs[1])
    } else { fallback_name.to_string() };
    (repo, "huggingface".into())
}

pub fn acquisition_models_root(home: &Path) -> PathBuf {
    if let Some(dir) = env_any_non_empty(&["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"]) { return PathBuf::from(dir); }
    home.join(if cfg!(target_os = "macos") { "Library/Caches/models" } else { ".nola/models" })
}

fn default_models_dir() -> PathBuf {
    env_any_non_empty(&["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"]).map(PathBuf::from)
        .or_else(|| env_non_empty("NOLA_HOME").map(|h| PathBuf::from(h).join("models")))
        .unwrap_or_else(|| env_any_non_empty(&["HOME", "USERPROFILE"]).map_or_else(|| PathBuf::from("."), PathBuf::from).join(".nola/models"))
}

fn allowed_model_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env_any_non_empty(&["NOLA_HOME", "HOME", "USERPROFILE"]) { dirs.push(acquisition_models_root(Path::new(&home))); }
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] { if let Some(v) = env_non_empty(key) { dirs.push(PathBuf::from(v)); } }
    if let Some(nola_home) = env_non_empty("NOLA_HOME") { dirs.push(PathBuf::from(nola_home).join("models")); }
    if let Some(home) = env_any_non_empty(&["HOME", "USERPROFILE"]) { dirs.push(PathBuf::from(home).join(".nola/models")); }
    if dirs.is_empty() { dirs.push(default_models_dir()); }
    dirs
}

fn reject_symlink_components(base: &Path, rel: &Path, err_msg: impl Fn(&Path) -> String) -> Result<PathBuf, String> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) { return Err(err_msg(&cur)); }
    }
    Ok(cur)
}

pub fn safe_model_dest_path(base_dir: &Path, filename: &str) -> Result<PathBuf, String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() { return Err("model destination filename must not be empty".into()); }
    let rel = validate_normal_rel_path(trimmed, || format!("unsafe model destination filename '{trimmed}': must be a relative path with normal segments only"))?;
    let candidate = base_dir.join(rel);
    if crate::data_sources::is_sensitive_local_path(&candidate) { return Err(format!("refused sensitive model destination path '{}'", candidate.display())); }
    if !path_within_workspace(base_dir, &candidate) { return Err(format!("model destination '{}' escapes base directory '{}'", candidate.display(), base_dir.display())); }
    reject_symlink_components(base_dir, rel, |cur| format!("model destination path '{}' traverses a symlink", cur.display()))?;
    Ok(candidate)
}

fn validate_model_dest_path(dest_trimmed: &str) -> Result<PathBuf, String> {
    if dest_trimmed.is_empty() { return Err("dest_path must not be empty".into()); }
    let raw = Path::new(dest_trimmed);
    if raw.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("dest_path '{dest_trimmed}' must not contain '..' traversal components"));
    }
    let candidate = if raw.is_absolute() { raw.to_path_buf() } else { safe_model_dest_path(&default_models_dir(), dest_trimmed)? };
    if crate::data_sources::is_sensitive_local_path(&candidate) {
        return Err(format!("refused sensitive model destination path '{}'", candidate.display()));
    }
    let bases = allowed_model_base_dirs();
    let Some(matched_base) = bases.iter().find(|base| path_within_workspace(base, &candidate)) else {
        return Err(format!("dest_path '{}' must reside inside the managed models directory", candidate.display()));
    };
    if let Ok(rel) = candidate.strip_prefix(matched_base) {
        reject_symlink_components(matched_base, rel, |cur| format!("dest_path '{}' traverses a symlink", cur.display()))?;
    }
    let part = PathBuf::from(format!("{}.part", candidate.display()));
    if fs::symlink_metadata(&part).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("download staging file '{}' must not be a symlink", part.display()));
    }
    Ok(candidate)
}

fn validate_download_redirect_target(current: &Url, location: &str) -> Result<(Url, String, Vec<std::net::SocketAddr>), String> {
    let next = current.join(location.trim()).map_err(|e| format!("invalid redirect Location '{location}': {e}"))?;
    if next.scheme() != "https" {
        return Err(format!("blocked redirect to non-HTTPS URL '{next}' (model downloads require https:// on redirects)"));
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

fn persist_download_state(manager_tasks: &Mutex<BTreeMap<String, ModelDownloadState>>, store: &Store, state: &ModelDownloadState) {
    let mut snapshot = Vec::new();
    if let Ok(mut guard) = manager_tasks.lock() {
        guard.insert(state.download_id.clone(), state.clone());
        if guard.len() > MAX_TRACKED_DOWNLOAD_TASKS {
            let mut finished: Vec<(String, i64)> = guard.iter().filter(|(_, s)| !is_download_active_status(&s.status)).map(|(k, s)| (k.clone(), s.updated_at_ms)).collect();
            finished.sort_by_key(|(_, ts)| *ts);
            for (old_id, _) in finished.into_iter().take(guard.len().saturating_sub(MAX_TRACKED_DOWNLOAD_TASKS)) { guard.remove(&old_id); }
        }
        snapshot.extend(guard.values().cloned());
    }
    sort_download_states(&mut snapshot);
    if let Ok(val) = serde_json::to_value(state) { let _ = store.set_kv(&format!("local_model_download:{}", state.download_id), &val); }
    if let Ok(val) = serde_json::to_value(snapshot.first().unwrap_or(state)) { let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &val); }
    if let Ok(all_val) = serde_json::to_value(&snapshot) { let _ = store.set_kv(KV_MODEL_DOWNLOADS_V2, &all_val); }
}

fn stream_file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("failed to open downloaded file: {e}"))?;
    let (mut hasher, mut buf) = (Sha256::new(), [0u8; 65_536]);
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("failed reading file for SHA-256: {e}"))?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

impl ModelDownloadManager {
    pub fn new() -> Self {
        Self { cancels: Mutex::new(BTreeMap::new()), tasks: Mutex::new(BTreeMap::new()), active_dests: Mutex::new(BTreeMap::new()) }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ModelDownloadManager> = OnceLock::new();
        GLOBAL.get_or_init(ModelDownloadManager::new)
    }

    fn release_active_download(&self, download_id: &str, dest_key: &str) {
        if let Ok(mut guard) = self.cancels.lock() {
            guard.remove(download_id);
        }
        if let Ok(mut dest_guard) = self.active_dests.lock() {
            if dest_guard.get(dest_key).map(String::as_str) == Some(download_id) {
                dest_guard.remove(dest_key);
            }
        }
    }

    fn persist_status(&self, store: &Store, state: &mut ModelDownloadState, status: &str) {
        state.status = status.into();
        state.speed_bytes_per_sec = None;
        state.updated_at_ms = now_ms();
        persist_download_state(&self.tasks, store, state);
    }

    /// Return all in-memory tracked download tasks (active first, then newest first).
    pub fn list_downloads(&self) -> Vec<ModelDownloadState> {
        let mut out: Vec<ModelDownloadState> = self.tasks.lock().map(|g| g.values().cloned().collect()).unwrap_or_default();
        sort_download_states(&mut out);
        out
    }

    /// Return all tracked download tasks merging persisted KV state with live in-memory state.
    pub fn list_downloads_with_store(&self, store: &Store) -> Vec<ModelDownloadState> {
        let mut by_id: BTreeMap<String, ModelDownloadState> = BTreeMap::new();
        if let Ok(Some(raw)) = store.get_kv(KV_MODEL_DOWNLOADS_V2) {
            if let Ok(persisted) = serde_json::from_value::<Vec<ModelDownloadState>>(raw) {
                for st in persisted { by_id.insert(st.download_id.clone(), st); }
            }
        } else if let Ok(Some(raw)) = store.get_kv(KV_MODEL_DOWNLOAD_STATUS) {
            if let Ok(st) = serde_json::from_value::<ModelDownloadState>(raw) {
                if st.status != "idle" && !st.download_id.is_empty() {
                    by_id.insert(st.download_id.clone(), st);
                }
            }
        }
        if let Ok(guard) = self.tasks.lock() {
            for (k, v) in guard.iter() { by_id.insert(k.clone(), v.clone()); }
        }
        let mut out: Vec<ModelDownloadState> = by_id.into_values().collect();
        sort_download_states(&mut out);
        out
    }

    /// Start (or resume via `Range: bytes=<existing>-`) a background local model download.
    /// Verifies HTTPS (or loopback HTTP for local mirrors/tests), streams into `<dest>.part`,
    /// verifies optional SHA-256, atomically renames to `<dest>`, and registers `LocalModelRecord`.
    pub fn start_download(&'static self, store: &Store, plan: ModelDownloadPlan) -> Result<ModelDownloadState, String> {
        let parsed = Url::parse(plan.url.trim()).map_err(|e| format!("invalid model download URL: {e}"))?;
        let is_loopback = is_loopback_parsed_url(&parsed);
        if parsed.scheme() != "https" && !(is_loopback && parsed.scheme() == "http") {
            return Err("model download URL must use https:// (or loopback http://)".into());
        }
        let resolved_remote = (!is_loopback)
            .then(|| nola_tools::web::resolve_and_validate_public_url(parsed.as_str()))
            .transpose()?;

        let dest_path = validate_model_dest_path(plan.dest_path.trim())?;
        if let Some(parent) = dest_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create download directory: {e}"))?;
        }
        let dest_path = validate_model_dest_path(&dest_path.display().to_string())?;
        let dest_key = dest_path.display().to_string();
        let part_path = PathBuf::from(format!("{dest_key}.part"));
        let download_id = plan.id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(new_id);

        {
            let mut dest_guard = self.active_dests.lock().map_err(|_| "download manager lock poisoned".to_string())?;
            if let Some(existing_id) = dest_guard.get(&dest_key).cloned() {
                if let Ok(tasks_guard) = self.tasks.lock() {
                    if let Some(existing) = tasks_guard.get(&existing_id) {
                        if is_download_active_status(&existing.status) {
                            return Ok(existing.clone());
                        }
                        // An exclusive lease is still held by a cancelling worker thread until it exits.
                        return Err("previous download for this destination is still cancelling; please retry shortly".into());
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
        if let Ok(mut guard) = self.cancels.lock() { guard.insert(download_id.clone(), Arc::clone(&cancel_flag)); }
        persist_download_state(&self.tasks, store, &initial_state);

        let (store_bg, mut state_bg, dest_key_bg) = (store.clone(), initial_state.clone(), dest_key.clone());
        let dl_short: String = download_id.chars().take(8).collect();
        let spawn_res = std::thread::Builder::new()
            .name(format!("nola-model-dl-{dl_short}"))
            .spawn(move || {
                let outcome: Result<(), String> = (|| {
                    const MAX_REDIRECTS: usize = 5;
                    let (mut current_url, mut current_is_loopback, mut current_remote, mut resp_opt) =
                        (parsed, is_loopback, resolved_remote, None);

                    let max_download_bytes = effective_model_download_cap(plan.expected_bytes);
                    const PARALLEL_CHUNKS: usize = 4;
                    const PARALLEL_MIN_BYTES: u64 = 8 * 1024 * 1024;

                    let build_pinned_client = |is_lb: bool, remote: &Option<(reqwest::Url, String, Vec<std::net::SocketAddr>)>| -> Result<reqwest::blocking::Client, String> {
                        let mut builder = reqwest::blocking::Client::builder()
                            .connect_timeout(Duration::from_secs(30))
                            .redirect(reqwest::redirect::Policy::none())
                            .user_agent("Nola/2.0");
                        if is_lb {
                            builder = builder.no_proxy();
                        } else if let Some((_, ref host, ref addrs)) = remote {
                            builder = builder.resolve_to_addrs(host, addrs);
                        }
                        builder.build().map_err(|e| e.to_string())
                    };

                    // First resolve redirects on a lightweight HEAD when starting fresh so we can
                    // use 4-way parallel HTTP Range downloads on servers that support byte ranges.
                    let mut parallel_done = false;
                    if existing_bytes == 0 {
                        let (mut head_url, mut head_lb, mut head_remote) = (current_url.clone(), current_is_loopback, current_remote.clone());
                        let mut head_ok: Option<u64> = None;
                        for hop in 0..=MAX_REDIRECTS {
                            let Ok(hc) = build_pinned_client(head_lb, &head_remote) else { break };
                            let Ok(hr) = hc.head(head_url.clone()).send() else { break };
                            let st = hr.status().as_u16();
                            if matches!(st, 301 | 302 | 303 | 307 | 308) {
                                if hop == MAX_REDIRECTS { break; }
                                let Some(loc) = hr.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else { break };
                                let Ok((nu, nh, na)) = validate_download_redirect_target(&head_url, loc) else { break };
                                head_url = nu.clone();
                                head_lb = false;
                                head_remote = Some((nu, nh, na));
                                continue;
                            }
                            if hr.status().is_success() {
                                let accepts = hr.headers().get(reqwest::header::ACCEPT_RANGES)
                                    .and_then(|v| v.to_str().ok())
                                    .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
                                if accepts {
                                    let head_len = hr.headers().get(reqwest::header::CONTENT_LENGTH)
                                        .and_then(|v| v.to_str().ok())
                                        .and_then(|s| s.trim().parse::<u64>().ok())
                                        .filter(|&n| n > 0)
                                        .or(plan.expected_bytes);
                                    if let Some(len) = head_len {
                                        if len >= PARALLEL_MIN_BYTES && len <= max_download_bytes {
                                            head_ok = Some(len);
                                        }
                                    }
                                }
                            }
                            break;
                        }

                        if let Some(total) = head_ok {
                            let parallel_part_path = PathBuf::from(format!("{dest_key_bg}.parallel.part"));
                            {
                                let f = OpenOptions::new().create(true).write(true).truncate(true).open(&parallel_part_path)
                                    .map_err(|e| format!("failed to create .parallel.part file: {e}"))?;
                                if let Err(e) = f.set_len(total) {
                                    let _ = fs::remove_file(&parallel_part_path);
                                    return Err(format!("failed to preallocate .parallel.part file: {e}"));
                                }
                            }
                            state_bg.downloaded_bytes = 0;
                            state_bg.total_bytes = Some(total);
                            state_bg.percent = 0.0;
                            state_bg.updated_at_ms = now_ms();
                            persist_download_state(&self.tasks, &store_bg, &state_bg);

                            let chunk_size = total.div_ceil(PARALLEL_CHUNKS as u64);
                            let dl_atomic = Arc::new(std::sync::atomic::AtomicU64::new(0));
                            let workers_done = Arc::new(std::sync::atomic::AtomicU64::new(0));
                            let chunk_abort = Arc::new(AtomicBool::new(false));
                            let chunk_err = Arc::new(Mutex::new(None::<String>));
                            let transfer_start = Instant::now();
                            let num_workers = (0..PARALLEL_CHUNKS).take_while(|i| (*i as u64) * chunk_size < total).count() as u64;

                            std::thread::scope(|scope| {
                                for idx in 0..num_workers as usize {
                                    let start = idx as u64 * chunk_size;
                                    let end = ((idx as u64 + 1) * chunk_size - 1).min(total - 1);
                                    let (u, lb, rem, pp) = (head_url.clone(), head_lb, head_remote.clone(), parallel_part_path.clone());
                                    let (cf, ca, ce, da, wd) = (
                                        Arc::clone(&cancel_flag), Arc::clone(&chunk_abort), Arc::clone(&chunk_err),
                                        Arc::clone(&dl_atomic), Arc::clone(&workers_done),
                                    );
                                    scope.spawn(move || {
                                        let r: Result<(), String> = (|| {
                                            let client = build_pinned_client(lb, &rem)?;
                                            let mut resp = client.get(u)
                                                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                                                .send()
                                                .map_err(|e| format!("parallel chunk request failed: {e}"))?;
                                            if resp.status().as_u16() != 206 {
                                                return Err(format!("parallel chunk returned HTTP {} (expected 206)", resp.status()));
                                            }
                                            let mut f = OpenOptions::new().write(true).open(&pp)
                                                .map_err(|e| format!("failed to open .parallel.part for chunk write: {e}"))?;
                                            std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(start))
                                                .map_err(|e| format!("chunk seek error: {e}"))?;
                                            let mut buf = [0u8; 65_536];
                                            let mut written = 0u64;
                                            let expected = end - start + 1;
                                            loop {
                                                if cf.load(Ordering::Relaxed) || ca.load(Ordering::Relaxed) {
                                                    return Ok(());
                                                }
                                                let n = resp.read(&mut buf).map_err(|e| format!("download stream error: {e}"))?;
                                                if n == 0 { break; }
                                                f.write_all(&buf[..n]).map_err(|e| format!("disk write error: {e}"))?;
                                                written = written.saturating_add(n as u64);
                                                da.fetch_add(n as u64, Ordering::Relaxed);
                                            }
                                            f.flush().map_err(|e| format!("disk flush error: {e}"))?;
                                            if !cf.load(Ordering::Relaxed) && !ca.load(Ordering::Relaxed) && written != expected {
                                                return Err(format!("chunk truncated ({written}/{expected} bytes)"));
                                            }
                                            Ok(())
                                        })();
                                        if let Err(e) = r {
                                            ca.store(true, Ordering::Relaxed);
                                            if let Ok(mut g) = ce.lock() { if g.is_none() { *g = Some(e); } }
                                        }
                                        wd.fetch_add(1, Ordering::Release);
                                    });
                                }

                                // Progress reporter loop while parallel chunk workers run.
                                while workers_done.load(Ordering::Acquire) < num_workers {
                                    std::thread::sleep(Duration::from_millis(150));
                                    let done = dl_atomic.load(Ordering::Relaxed);
                                    if done != state_bg.downloaded_bytes {
                                        state_bg.downloaded_bytes = done;
                                        state_bg.percent = compute_percent(done, Some(total));
                                        let elapsed = transfer_start.elapsed().as_secs_f64();
                                        if elapsed > 0.05 {
                                            state_bg.speed_bytes_per_sec = Some((done as f64 / elapsed) as u64);
                                        }
                                        state_bg.updated_at_ms = now_ms();
                                        persist_download_state(&self.tasks, &store_bg, &state_bg);
                                    }
                                }
                            });

                            if cancel_flag.load(Ordering::Relaxed) {
                                let _ = fs::remove_file(&parallel_part_path);
                                self.persist_status(&store_bg, &mut state_bg, "cancelled");
                                return Ok(());
                            }
                            if let Some(err) = chunk_err.lock().ok().and_then(|mut g| g.take()) {
                                let _ = fs::remove_file(&parallel_part_path);
                                return Err(err);
                            }
                            fs::rename(&parallel_part_path, &part_path).map_err(|e| {
                                let _ = fs::remove_file(&parallel_part_path);
                                format!("failed to commit parallel .part file: {e}")
                            })?;
                            state_bg.downloaded_bytes = dl_atomic.load(Ordering::Relaxed);
                            state_bg.percent = compute_percent(state_bg.downloaded_bytes, Some(total));
                            state_bg.updated_at_ms = now_ms();
                            persist_download_state(&self.tasks, &store_bg, &state_bg);
                            parallel_done = true;
                        }
                    }

                    if !parallel_done {
                    for hop in 0..=MAX_REDIRECTS {
                        let client = build_pinned_client(current_is_loopback, &current_remote)?;
                        let mut req = client.get(current_url.clone());
                        if existing_bytes > 0 {
                            req = req.header(reqwest::header::RANGE, format!("bytes={existing_bytes}-"));
                        }
                        let resp = req.send().map_err(|e| format!("download request failed: {e}"))?;
                        let status_u16 = resp.status().as_u16();
                        if matches!(status_u16, 301 | 302 | 303 | 307 | 308) {
                            if hop == MAX_REDIRECTS {
                                return Err(format!("download exceeded maximum of {MAX_REDIRECTS} redirects"));
                            }
                            let loc = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok())
                                .ok_or_else(|| format!("redirect HTTP {status_u16} missing Location header"))?;
                            let (next_url, next_host, next_addrs) = validate_download_redirect_target(&current_url, loc)?;
                            current_url = next_url.clone();
                            current_is_loopback = false;
                            current_remote = Some((next_url, next_host, next_addrs));
                            continue;
                        }
                        resp_opt = Some(resp);
                        break;
                    }

                    let mut resp = resp_opt.ok_or_else(|| "download failed without final HTTP response".to_string())?;
                    let status_code = resp.status();

                    if status_code.as_u16() == 416 && existing_bytes > 0 {
                        if existing_bytes > max_download_bytes {
                            let _ = fs::remove_file(&part_path);
                            return Err(format!("download size {existing_bytes} bytes exceeds maximum allowed {max_download_bytes} bytes"));
                        }
                        state_bg.downloaded_bytes = existing_bytes;
                        state_bg.total_bytes = Some(existing_bytes);
                        state_bg.percent = 100.0;
                    } else if status_code.is_success() || status_code.as_u16() == 206 {
                        let is_partial = status_code.as_u16() == 206 && existing_bytes > 0;
                        let total = if is_partial {
                            resp.content_length().map(|rem| existing_bytes.saturating_add(rem)).or(plan.expected_bytes)
                        } else {
                            resp.content_length().or(plan.expected_bytes)
                        };
                        if let Some(t) = total.filter(|&t| t > max_download_bytes) {
                            return Err(format!("download size {t} bytes exceeds maximum allowed {max_download_bytes} bytes"));
                        }
                        let mut file = if is_partial {
                            state_bg.downloaded_bytes = existing_bytes;
                            OpenOptions::new().create(true).append(true).open(&part_path)
                                .map_err(|e| format!("failed to open .part for resume: {e}"))?
                        } else {
                            state_bg.downloaded_bytes = 0;
                            OpenOptions::new().create(true).write(true).truncate(true).open(&part_path)
                                .map_err(|e| format!("failed to create .part file: {e}"))?
                        };
                        state_bg.total_bytes = total;
                        state_bg.percent = compute_percent(state_bg.downloaded_bytes, total);
                        state_bg.updated_at_ms = now_ms();
                        persist_download_state(&self.tasks, &store_bg, &state_bg);

                        let mut buf = [0u8; 65_536];
                        let (mut since_flush_bytes, mut last_persist, transfer_start, start_bytes) =
                            (0u64, Instant::now(), Instant::now(), state_bg.downloaded_bytes);
                        loop {
                            if cancel_flag.load(Ordering::Relaxed) {
                                self.persist_status(&store_bg, &mut state_bg, "cancelled");
                                return Ok(());
                            }
                            let n = resp.read(&mut buf).map_err(|e| format!("download stream error: {e}"))?;
                            if n == 0 { break; }
                            let next_downloaded = state_bg.downloaded_bytes.saturating_add(n as u64);
                            if next_downloaded > max_download_bytes {
                                drop(file);
                                let _ = fs::remove_file(&part_path);
                                return Err(format!("download exceeded maximum allowed size of {max_download_bytes} bytes"));
                            }
                            file.write_all(&buf[..n]).map_err(|e| format!("disk write error: {e}"))?;
                            state_bg.downloaded_bytes = next_downloaded;
                            since_flush_bytes = since_flush_bytes.saturating_add(n as u64);
                            if since_flush_bytes >= 262_144 || last_persist.elapsed() >= Duration::from_millis(200) {
                                state_bg.percent = compute_percent(state_bg.downloaded_bytes, state_bg.total_bytes);
                                let elapsed = transfer_start.elapsed().as_secs_f64();
                                if elapsed > 0.05 {
                                    state_bg.speed_bytes_per_sec = Some((state_bg.downloaded_bytes.saturating_sub(start_bytes) as f64 / elapsed) as u64);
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
                    }

                    if cancel_flag.load(Ordering::Relaxed) {
                        self.persist_status(&store_bg, &mut state_bg, "cancelled");
                        return Ok(());
                    }

                    state_bg.percent = compute_percent(state_bg.downloaded_bytes, state_bg.total_bytes.or(Some(state_bg.downloaded_bytes)));
                    self.persist_status(&store_bg, &mut state_bg, "verifying");

                    let computed_sha = stream_file_sha256_hex(&part_path)?;
                    if let Some(expected_sha) = plan.sha256.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        if !computed_sha.eq_ignore_ascii_case(expected_sha) {
                            let _ = fs::remove_file(&part_path);
                            return Err(format!("SHA-256 mismatch: expected {expected_sha}, got {computed_sha}"));
                        }
                    }
                    state_bg.sha256 = Some(computed_sha);

                    fs::rename(&part_path, &dest_path).map_err(|e| format!("atomic rename failed: {e}"))?;
                    let final_size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(state_bg.downloaded_bytes);
                    let dest_path_str = dest_path.display().to_string();
                    let existing_id = store_bg
                        .list_module_records::<LocalModelRecord>(KIND_LOCAL_MODEL)
                        .ok()
                        .and_then(|recs| recs.into_iter().find(|r| r.path.as_deref() == Some(dest_path_str.as_str())).map(|r| r.id));
                    let model_rec = LocalModelRecord {
                        id: existing_id.unwrap_or_else(new_id),
                        name: plan.name.clone(),
                        engine: plan.engine.clone(),
                        path: Some(dest_path_str),
                        size_bytes: final_size,
                        quantization: plan.quantization.clone(),
                        installed: true,
                        updated_at_ms: now_ms(),
                    };
                    store_bg.put_module_record(KIND_LOCAL_MODEL, &model_rec.id, &model_rec)
                        .map_err(|e| format!("failed to register local model: {e}"))?;

                    state_bg.downloaded_bytes = final_size;
                    state_bg.total_bytes = Some(final_size);
                    state_bg.percent = 100.0;
                    state_bg.model_id = Some(model_rec.id);
                    self.persist_status(&store_bg, &mut state_bg, "installed");
                    Ok(())
                })();

                if let Err(err) = outcome {
                    state_bg.error = Some(err);
                    self.persist_status(&store_bg, &mut state_bg, "failed");
                }
                self.release_active_download(&state_bg.download_id, &dest_key_bg);
            });

        if let Err(e) = spawn_res {
            self.release_active_download(&download_id, &dest_key);
            return Err(format!("failed to spawn download thread: {e}"));
        }
        Ok(initial_state)
    }

    pub fn cancel_download_for_path(&self, store: &Store, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() { return; }
        let ids: Vec<String> = self.active_dests.lock().ok()
            .map(|g| g.iter().filter(|(d, _)| d.as_str() == trimmed).map(|(_, id)| id.clone()).collect()).unwrap_or_default();
        for id in ids { let _ = self.cancel_download(store, Some(&id)); }
    }

    pub fn cancel_download(&self, store: &Store, download_id: Option<&str>) -> Result<Value, String> {
        let target_id = download_id.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
            .or_else(|| self.list_downloads().into_iter().find(|d| is_download_active_status(&d.status)).map(|d| d.download_id))
            .or_else(|| {
                store.get_kv(KV_MODEL_DOWNLOADS_V2).ok().flatten()
                    .and_then(|v| v.as_array().cloned())
                    .into_iter().flatten()
                    .find(|item| item.get("status").and_then(Value::as_str).is_some_and(is_download_active_status))
                    .and_then(|item| item.get("downloadId").or_else(|| item.get("id")).and_then(Value::as_str).map(ToString::to_string))
            })
            .unwrap_or_default();
        let mut found = false;
        if !target_id.is_empty() {
            if let Ok(g) = self.cancels.lock() { if let Some(f) = g.get(&target_id) { f.store(true, Ordering::Relaxed); found = true; } }
            let updated = self.tasks.lock().ok().and_then(|mut g| {
                let st = g.get_mut(&target_id).filter(|s| is_download_active_status(&s.status))?;
                st.status = "cancelled".into(); st.speed_bytes_per_sec = None; st.updated_at_ms = now_ms();
                Some(st.clone())
            });
            if let Some(st) = updated {
                persist_download_state(&self.tasks, store, &st);
            } else {
                if let Ok(Some(mut st)) = store.get_kv(&format!("local_model_download:{target_id}")) {
                    if let Some(obj) = st.as_object_mut().filter(|o| o.get("status").and_then(Value::as_str).is_some_and(is_download_active_status)) {
                        obj.insert("status".into(), json!("cancelled"));
                        obj.insert("updatedAtMs".into(), json!(now_ms()));
                        let _ = store.set_kv(&format!("local_model_download:{target_id}"), &st);
                        let _ = store.set_kv(KV_MODEL_DOWNLOAD_STATUS, &st);
                        found = true;
                    }
                }
                if let Ok(Some(mut v2)) = store.get_kv(KV_MODEL_DOWNLOADS_V2) {
                    if let Some(arr) = v2.as_array_mut() {
                        let mut changed = false;
                        for item in arr.iter_mut() {
                            let id_match = item.get("downloadId").or_else(|| item.get("id")).and_then(Value::as_str) == Some(target_id.as_str());
                            if id_match && item.get("status").and_then(Value::as_str).is_some_and(is_download_active_status) {
                                if let Some(obj) = item.as_object_mut() {
                                    obj.insert("status".into(), json!("cancelled"));
                                    obj.insert("updatedAtMs".into(), json!(now_ms()));
                                    changed = true;
                                    found = true;
                                }
                            }
                        }
                        if changed { let _ = store.set_kv(KV_MODEL_DOWNLOADS_V2, &v2); }
                    }
                }
            }
        }
        Ok(json!({"downloadId": target_id, "cancelRequested": found}))
    }

    pub fn current_status(&self, store: &Store) -> Value {
        if let Some(v) = self.list_downloads().first().and_then(|p| serde_json::to_value(p).ok()) { return v; }
        let mut val = store.get_kv(KV_MODEL_DOWNLOAD_STATUS).ok().flatten().unwrap_or_else(|| json!({"status": "idle"}));
        if let Some(obj) = val.as_object_mut().filter(|o| o.get("status").and_then(Value::as_str).unwrap_or("idle") != "idle") {
            if obj.get("status").and_then(Value::as_str) == Some("completed") { obj.insert("status".into(), json!("installed")); }
            if !obj.contains_key("id") { if let Some(dl_id) = obj.get("downloadId").cloned() { obj.insert("id".into(), dl_id); } }
            if obj.get("repository").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty()) {
                let name = obj.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let (repo, src) = obj.get("url").and_then(Value::as_str).and_then(|u| Url::parse(u).ok())
                    .map_or_else(|| (name.clone(), default_download_source()), |u| derive_download_repo_and_source(&u, &name));
                obj.insert("repository".into(), json!(repo));
                obj.entry("source").or_insert_with(|| json!(src));
            } else {
                obj.entry("source").or_insert_with(|| json!(default_download_source()));
            }
        }
        val
    }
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
    let gpu = hardware["gpu"].as_str().unwrap_or("").to_ascii_lowercase();
    (
        ["nvidia", "geforce", "rtx", "quadro", "tesla"].iter().any(|k| gpu.contains(k)),
        ["radeon", "amd", "intel"].iter().any(|k| gpu.contains(k)),
    )
}

fn read_managed_runtime_meta(engine: &str) -> Option<ManagedRuntimeMeta> {
    serde_json::from_str(&fs::read_to_string(managed_engine_runtime_dir(engine).join("runtime-meta.json")).ok()?).ok()
}

pub fn available_llama_cpp_variants_for(
    os: &str, arch: &str, has_nvidia: bool, has_amd_or_intel_gpu: bool,
) -> Vec<LlamaRuntimeVariant> {
    let tag = llama_cpp_release_tag();
    let cuda_ver = llama_cpp_cuda_version();
    let v = |id: &str, label: String, backend: &str, recommended: bool, assets: Vec<String>| LlamaRuntimeVariant {
        id: id.into(), label, os: os.into(), arch: arch.into(), backend: backend.into(), recommended, assets,
    };
    match (os, arch) {
        ("macos", "aarch64") => vec![v("macos-arm64-metal", "macOS Apple Silicon (Metal)".into(), "metal", true, vec![format!("llama-{tag}-bin-macos-arm64.tar.gz")])],
        ("macos", "x86_64") => vec![v("macos-x64-cpu", "macOS Intel x64 (CPU)".into(), "cpu", true, vec![format!("llama-{tag}-bin-macos-x64.tar.gz")])],
        ("windows", "x86_64") => vec![
            v("win-x64-cuda", format!("Windows x64 (NVIDIA CUDA {cuda_ver})"), "cuda", has_nvidia, vec![
                format!("llama-{tag}-bin-win-cuda-{cuda_ver}-x64.zip"),
                format!("cudart-llama-bin-win-cuda-{cuda_ver}-x64.zip"),
            ]),
            v("win-x64-vulkan", "Windows x64 (Vulkan GPU)".into(), "vulkan", !has_nvidia && has_amd_or_intel_gpu, vec![format!("llama-{tag}-bin-win-vulkan-x64.zip")]),
            v("win-x64-cpu", "Windows x64 (CPU)".into(), "cpu", !has_nvidia && !has_amd_or_intel_gpu, vec![format!("llama-{tag}-bin-win-cpu-x64.zip")]),
        ],
        ("windows", "aarch64") => vec![v("win-arm64-cpu", "Windows ARM64 (CPU)".into(), "cpu", true, vec![format!("llama-{tag}-bin-win-cpu-arm64.zip")])],
        ("linux", "x86_64") => vec![
            v("linux-x64-vulkan", "Linux x64 (Vulkan)".into(), "vulkan", has_nvidia || has_amd_or_intel_gpu, vec![format!("llama-{tag}-bin-ubuntu-vulkan-x64.tar.gz")]),
            v("linux-x64-cpu", "Linux x64 (CPU)".into(), "cpu", !(has_nvidia || has_amd_or_intel_gpu), vec![format!("llama-{tag}-bin-ubuntu-x64.tar.gz")]),
        ],
        ("linux", "aarch64") => vec![v("linux-arm64-cpu", "Linux ARM64 (CPU)".into(), "cpu", true, vec![format!("llama-{tag}-bin-ubuntu-arm64.tar.gz")])],
        _ => Vec::new(),
    }
}

pub fn available_llama_cpp_variants() -> Vec<LlamaRuntimeVariant> {
    let (has_nvidia, has_amd_or_intel) = detect_gpu_vendor_flags(&probe_hardware());
    available_llama_cpp_variants_for(std::env::consts::OS, std::env::consts::ARCH, has_nvidia, has_amd_or_intel)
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
    fn new_state(
        task_id: String, engine: String, variant: Option<String>,
        status: &str, percent: f64, message: Option<String>, ts: i64,
    ) -> Self {
        Self {
            task_id, engine, variant, status: status.into(), phase: status.into(),
            downloaded_bytes: 0, total_bytes: None, percent, speed_bytes_per_sec: 0,
            message, error: None, started_at_ms: ts, updated_at_ms: ts,
        }
    }

    pub fn idle(engine: &str) -> Self {
        Self::new_state(String::new(), engine.into(), None, "idle", 0.0, None, 0)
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

fn wants_llama_variant_switch(canonical: &str, opt_in_install: bool, requested: Option<&str>, probed: &Value) -> bool {
    let managed = probed["managed"].as_bool().unwrap_or(false);
    let installed = probed["installedVariant"].as_str();
    canonical == "llama.cpp"
        && opt_in_install
        && requested.is_some()
        && (!managed || installed.is_none_or(|cur| !cur.eq_ignore_ascii_case(requested.unwrap_or(""))))
}

impl ManagedEngineSetupManager {
    pub fn new() -> Self {
        Self { state: Mutex::new(EngineSetupState::idle("llama.cpp")), cancel_flag: Mutex::new(None) }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ManagedEngineSetupManager> = OnceLock::new();
        GLOBAL.get_or_init(ManagedEngineSetupManager::new)
    }

    pub fn current_status(&self) -> EngineSetupState {
        self.state.lock().map(|s| s.clone()).unwrap_or_else(|_| EngineSetupState::idle("llama.cpp"))
    }

    pub fn cancel(&self) -> EngineSetupState {
        if let Ok(guard) = self.cancel_flag.lock() {
            if let Some(flag) = guard.as_ref() { flag.store(true, Ordering::Relaxed); }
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

    fn finish_task_state(&self, task_id: &str, status: &str, percent: Option<f64>, msg: Option<String>, err: Option<String>, variant: Option<String>) {
        self.update_state(|st| {
            if st.task_id != task_id { return; }
            if let Some(v) = variant { st.variant = Some(v); }
            st.status = status.into();
            st.phase = status.into();
            st.speed_bytes_per_sec = 0;
            if let Some(p) = percent { st.percent = p; }
            st.error = err;
            st.message = msg;
        });
    }

    pub fn start_async(&'static self, engine: &str, opt_in_install: bool, variant: Option<&str>) -> EngineSetupState {
        let probed = probe_engine_status(engine);
        let canonical = probed["engine"].as_str().unwrap_or(engine).to_string();
        let requested_variant = variant.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);

        if let Ok(st) = self.state.lock() {
            if st.is_active() { return st.clone(); }
        }

        let ready = probed["ready"].as_bool().unwrap_or(false);
        let installed_variant = probed["installedVariant"].as_str();
        let now = now_ms();
        if ready && !wants_llama_variant_switch(&canonical, opt_in_install, requested_variant.as_deref(), &probed) {
            let done = EngineSetupState::new_state(
                new_id(), canonical, installed_variant.map(ToString::to_string).or(requested_variant),
                "completed", 100.0,
                probed["message"].as_str().map(ToString::to_string).or_else(|| Some("Engine already ready".into())),
                now,
            );
            if let Ok(mut st) = self.state.lock() { *st = done.clone(); }
            return done;
        }

        if !opt_in_install {
            let idle = EngineSetupState::idle(&canonical);
            if let Ok(mut st) = self.state.lock() { *st = idle.clone(); }
            return idle;
        }

        let task_id = new_id();
        let initial = EngineSetupState::new_state(
            task_id.clone(), canonical.clone(), requested_variant.clone(),
            "downloading", 0.0, Some(format!("Starting {canonical} runtime installation")), now,
        );
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut st) = self.state.lock() { *st = initial.clone(); }
        if let Ok(mut cf) = self.cancel_flag.lock() { *cf = Some(Arc::clone(&cancel_flag)); }

        let (task_id_bg, canonical_bg, variant_bg) = (task_id.clone(), canonical.clone(), requested_variant);
        let task_short: String = task_id.chars().take(8).collect();
        let spawn_res = std::thread::Builder::new()
            .name(format!("nola-engine-setup-{task_short}"))
            .spawn(move || {
                let is_cancelled = || cancel_flag.load(Ordering::Relaxed);
                if canonical_bg == "llama.cpp" {
                    let res = install_managed_llama_cpp_runtime_variant_with_progress(
                        variant_bg.as_deref(),
                        Some(&cancel_flag),
                        Some(&|phase, downloaded, total, speed, msg| {
                            self.update_state(|st| {
                                if st.task_id != task_id_bg { return; }
                                st.status = phase.to_string();
                                st.phase = phase.to_string();
                                st.downloaded_bytes = downloaded;
                                if total.is_some() { st.total_bytes = total; }
                                st.percent = compute_percent(downloaded, st.total_bytes);
                                st.speed_bytes_per_sec = speed;
                                if let Some(m) = msg { st.message = Some(m.to_string()); }
                            });
                        }),
                    );
                    match res {
                        Ok((_, installed_var)) => {
                            let post = probe_engine_status(&canonical_bg);
                            if post["ready"].as_bool().unwrap_or(false) {
                                let msg = post["message"].as_str().map(ToString::to_string).or_else(|| Some("llama.cpp runtime installed".into()));
                                self.finish_task_state(&task_id_bg, "completed", Some(100.0), msg, None, Some(installed_var.id));
                            } else {
                                let err = post["message"].as_str().unwrap_or("llama.cpp runtime installed but binary is not ready").to_string();
                                self.finish_task_state(&task_id_bg, "failed", None, Some(err.clone()), Some(err), Some(installed_var.id));
                            }
                        }
                        Err(err) if is_cancelled() || err == "cancelled" => {
                            self.finish_task_state(&task_id_bg, "cancelled", None, Some("Engine installation cancelled".into()), None, None);
                        }
                        Err(err) => {
                            let msg = format!("Managed llama.cpp runtime install failed: {err}");
                            self.finish_task_state(&task_id_bg, "failed", None, Some(msg), Some(err), None);
                        }
                    }
                } else {
                    let setup = run_engine_setup_with_opt_in_and_variant(&canonical_bg, true, variant_bg.as_deref());
                    let post_ready = setup["ready"].as_bool().unwrap_or(false);
                    let err_opt = setup["error"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
                    let msg_opt = setup["message"].as_str().map(ToString::to_string);
                    if is_cancelled() {
                        self.finish_task_state(&task_id_bg, "cancelled", None, Some("Engine installation cancelled".into()), None, None);
                    } else if post_ready && err_opt.is_none() {
                        self.finish_task_state(&task_id_bg, "completed", Some(100.0), msg_opt.or_else(|| Some("Engine installed".into())), None, None);
                    } else {
                        let err_str = err_opt.unwrap_or_else(|| msg_opt.clone().unwrap_or_else(|| format!("Failed to install {canonical_bg}")));
                        self.finish_task_state(&task_id_bg, "failed", None, msg_opt, Some(err_str), None);
                    }
                }
                if let Ok(mut cf) = self.cancel_flag.lock() { *cf = None; }
            });

        if let Err(e) = spawn_res {
            let err_msg = format!("failed to spawn engine setup thread: {e}");
            self.finish_task_state(&task_id, "failed", None, Some(err_msg.clone()), Some(err_msg), None);
            if let Ok(mut cf) = self.cancel_flag.lock() { *cf = None; }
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
        if let Some(cb) = progress { cb(phase, downloaded, total, speed, msg); }
    };
    let available = available_llama_cpp_variants();
    if available.is_empty() {
        return Err("unsupported_platform_for_llama_cpp_download".into());
    }
    let variant = match variant_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(req_id) => available
            .iter()
            .find(|v| v.id.eq_ignore_ascii_case(req_id))
            .cloned()
            .ok_or_else(|| {
                let ids: Vec<&str> = available.iter().map(|v| v.id.as_str()).collect();
                format!("unknown llama.cpp runtime variant '{req_id}'; available variants: {}", ids.join(", "))
            })?,
        None => available
            .iter()
            .find(|v| v.recommended)
            .or_else(|| available.first())
            .cloned()
            .ok_or_else(|| "unsupported_platform_for_llama_cpp_download".to_string())?,
    };

    let base = env_non_empty("NOLA_LLAMA_RELEASE_BASE")
        .unwrap_or_else(|| "https://github.com/ggml-org/llama.cpp/releases/download".into());
    let base_host_lc = Url::parse(&base)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    let tag = llama_cpp_release_tag();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .user_agent("Nola/2.0")
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            let target = attempt.url();
            let host = target.host_str().map(str::to_ascii_lowercase).unwrap_or_default();
            let allowed_host = base_host_lc.as_deref() == Some(host.as_str())
                || host == "github.com"
                || host.ends_with(".github.com")
                || host == "githubusercontent.com"
                || host.ends_with(".githubusercontent.com");
            let scheme_ok = target.scheme() == "https"
                || (base_host_lc.as_deref() == Some(host.as_str()) && matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1"));
            if allowed_host && scheme_ok {
                attempt.follow()
            } else {
                let err_msg = format!("blocked llama.cpp release redirect to '{}'", target);
                attempt.error(err_msg)
            }
        }))
        .build()
        .map_err(|e| format!("http client build failed: {e}"))?;

    let runtime_dir = managed_engine_runtime_dir("llama.cpp");
    if let Some(parent) = runtime_dir.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create runtime parent dir {}: {e}", parent.display()))?;
    }
    let staging_dir = runtime_dir.with_file_name(format!("llama.cpp.staging-{}", new_id()));
    fs::create_dir_all(&staging_dir).map_err(|e| format!("failed to create staging dir {}: {e}", staging_dir.display()))?;

    let staged_res: Result<(), String> = (|| {
        const MAX_ASSET_BYTES: u64 = 1024 * 1024 * 1024;
        const PARALLEL_CHUNKS: usize = 4;
        const PARALLEL_MIN_BYTES: u64 = 8 * 1024 * 1024;
        let (mut staged_archives, mut cumulative_downloaded, mut cumulative_total, download_started) =
            (Vec::new(), 0u64, None::<u64>, Instant::now());
        for (idx, asset) in variant.assets.iter().enumerate() {
            if is_cancelled() { return Err("cancelled".into()); }
            let url = format!("{}/{}/{}", base.trim_end_matches('/'), tag, asset);
            let parsed = Url::parse(&url).map_err(|e| format!("invalid release url: {e}"))?;
            let is_zip = asset.ends_with(".zip");
            let archive_path = staging_dir.join(if is_zip { format!("llama-release-{idx}.zip") } else { format!("llama-release-{idx}.tar.gz") });
            let dl_msg = format!("Downloading {asset}");

            let parallel_probe = client.head(parsed.clone()).send().ok().and_then(|hr| {
                if !hr.status().is_success() { return None; }
                let accepts = hr.headers().get(reqwest::header::ACCEPT_RANGES)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
                if !accepts { return None; }
                let total = hr.headers().get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .filter(|&n| n >= PARALLEL_MIN_BYTES && n <= MAX_ASSET_BYTES)?;
                Some((hr.url().clone(), total))
            });

            if let Some((final_url, total)) = parallel_probe {
                cumulative_total = Some(cumulative_total.unwrap_or(0).saturating_add(total));
                report("downloading", cumulative_downloaded, cumulative_total, 0, Some(&dl_msg));
                let parallel_part = archive_path.with_extension("parallel.part");
                {
                    let f = OpenOptions::new().create(true).write(true).truncate(true).open(&parallel_part)
                        .map_err(|e| format!("failed to create archive temp file: {e}"))?;
                    if let Err(e) = f.set_len(total) {
                        let _ = fs::remove_file(&parallel_part);
                        return Err(format!("failed to preallocate archive temp file: {e}"));
                    }
                }
                let chunk_size = total.div_ceil(PARALLEL_CHUNKS as u64);
                let base_downloaded = cumulative_downloaded;
                let dl_atomic = Arc::new(std::sync::atomic::AtomicU64::new(0));
                let workers_done = Arc::new(std::sync::atomic::AtomicU64::new(0));
                let chunk_abort = Arc::new(AtomicBool::new(false));
                let chunk_err = Arc::new(Mutex::new(None::<String>));
                let num_workers = (0..PARALLEL_CHUNKS).take_while(|i| (*i as u64) * chunk_size < total).count() as u64;

                std::thread::scope(|scope| {
                    for w_idx in 0..num_workers as usize {
                        let start = w_idx as u64 * chunk_size;
                        let end = ((w_idx as u64 + 1) * chunk_size - 1).min(total - 1);
                        let (c, u, pp, cf) = (client.clone(), final_url.clone(), parallel_part.clone(), cancel_flag);
                        let (ca, ce, da, wd) = (
                            Arc::clone(&chunk_abort), Arc::clone(&chunk_err),
                            Arc::clone(&dl_atomic), Arc::clone(&workers_done),
                        );
                        scope.spawn(move || {
                            let r: Result<(), String> = (|| {
                                let mut resp = c.get(u)
                                    .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                                    .send()
                                    .map_err(|e| format!("parallel archive chunk request failed: {e}"))?;
                                if resp.status().as_u16() != 206 {
                                    return Err(format!("parallel archive chunk returned HTTP {} (expected 206)", resp.status()));
                                }
                                let mut f = OpenOptions::new().write(true).open(&pp)
                                    .map_err(|e| format!("failed to open archive temp file for chunk write: {e}"))?;
                                std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(start))
                                    .map_err(|e| format!("archive chunk seek error: {e}"))?;
                                let mut buf = [0u8; 65_536];
                                let mut written = 0u64;
                                let expected = end - start + 1;
                                loop {
                                    if cf.is_some_and(|flag| flag.load(Ordering::Relaxed)) || ca.load(Ordering::Relaxed) {
                                        return Ok(());
                                    }
                                    let n = resp.read(&mut buf).map_err(|e| format!("failed to read archive stream: {e}"))?;
                                    if n == 0 { break; }
                                    f.write_all(&buf[..n]).map_err(|e| format!("failed to save archive: {e}"))?;
                                    written = written.saturating_add(n as u64);
                                    da.fetch_add(n as u64, Ordering::Relaxed);
                                }
                                f.flush().map_err(|e| format!("failed to flush archive: {e}"))?;
                                if !cf.is_some_and(|flag| flag.load(Ordering::Relaxed)) && !ca.load(Ordering::Relaxed) && written != expected {
                                    return Err(format!("archive chunk truncated ({written}/{expected} bytes)"));
                                }
                                Ok(())
                            })();
                            if let Err(e) = r {
                                ca.store(true, Ordering::Relaxed);
                                if let Ok(mut g) = ce.lock() { if g.is_none() { *g = Some(e); } }
                            }
                            wd.fetch_add(1, Ordering::Release);
                        });
                    }

                    let mut last_reported = 0u64;
                    while workers_done.load(Ordering::Acquire) < num_workers {
                        std::thread::sleep(Duration::from_millis(150));
                        let done = dl_atomic.load(Ordering::Relaxed);
                        if done != last_reported {
                            last_reported = done;
                            let total_dl = base_downloaded.saturating_add(done);
                            let elapsed = download_started.elapsed().as_secs_f64();
                            let speed = if elapsed > 0.05 { (total_dl as f64 / elapsed) as u64 } else { 0 };
                            report("downloading", total_dl, cumulative_total, speed, Some(&dl_msg));
                        }
                    }
                });

                if is_cancelled() {
                    let _ = fs::remove_file(&parallel_part);
                    return Err("cancelled".into());
                }
                if let Some(err) = chunk_err.lock().ok().and_then(|mut g| g.take()) {
                    let _ = fs::remove_file(&parallel_part);
                    return Err(err);
                }
                fs::rename(&parallel_part, &archive_path).map_err(|e| {
                    let _ = fs::remove_file(&parallel_part);
                    format!("failed to commit archive temp file: {e}")
                })?;
                cumulative_downloaded = base_downloaded.saturating_add(dl_atomic.load(Ordering::Relaxed));
                let elapsed = download_started.elapsed().as_secs_f64();
                let speed = if elapsed > 0.05 { (cumulative_downloaded as f64 / elapsed) as u64 } else { 0 };
                report("downloading", cumulative_downloaded, cumulative_total, speed, Some(&dl_msg));
            } else {
                let resp = client.get(parsed).send().map_err(|e| format!("failed to download llama.cpp release ({url}): {e}"))?;
                if !resp.status().is_success() {
                    return Err(format!("llama.cpp release HTTP {} for {url}", resp.status().as_u16()));
                }
                if let Some(cl) = resp.content_length() {
                    cumulative_total = Some(cumulative_total.unwrap_or(0).saturating_add(cl));
                }
                report("downloading", cumulative_downloaded, cumulative_total, 0, Some(&dl_msg));
                {
                    let mut out = fs::File::create(&archive_path).map_err(|e| format!("failed to write archive: {e}"))?;
                    let mut limited = resp.take(MAX_ASSET_BYTES);
                    let (mut buf, mut since_report_bytes, mut last_report) = ([0u8; 65_536], 0u64, Instant::now());
                    loop {
                        if is_cancelled() { return Err("cancelled".into()); }
                        let n = limited.read(&mut buf).map_err(|e| format!("failed to read archive stream: {e}"))?;
                        if n == 0 { break; }
                        out.write_all(&buf[..n]).map_err(|e| format!("failed to save archive: {e}"))?;
                        cumulative_downloaded = cumulative_downloaded.saturating_add(n as u64);
                        since_report_bytes = since_report_bytes.saturating_add(n as u64);
                        if since_report_bytes >= 131_072 || last_report.elapsed() >= Duration::from_millis(150) {
                            let elapsed = download_started.elapsed().as_secs_f64();
                            let speed = if elapsed > 0.05 { (cumulative_downloaded as f64 / elapsed) as u64 } else { 0 };
                            report("downloading", cumulative_downloaded, cumulative_total, speed, Some(&dl_msg));
                            since_report_bytes = 0;
                            last_report = Instant::now();
                        }
                    }
                    out.flush().map_err(|e| format!("failed to flush archive: {e}"))?;
                }
            }
            staged_archives.push((archive_path, is_zip));
        }

        if is_cancelled() { return Err("cancelled".into()); }
        let total_final = cumulative_total.or(Some(cumulative_downloaded));
        report("verifying", cumulative_downloaded, total_final, 0, Some("Verifying downloaded llama.cpp archive"));
        for (archive_path, _) in &staged_archives {
            if is_cancelled() { return Err("cancelled".into()); }
            if fs::metadata(archive_path).map_or(0, |m| m.len()) == 0 {
                return Err(format!("downloaded archive {} is empty", archive_path.display()));
            }
        }

        report("extracting", cumulative_downloaded, total_final, 0, Some("Extracting llama.cpp runtime"));
        let extract_dir = staging_dir.join("extracted");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("failed to create staging extract dir {}: {e}", extract_dir.display()))?;

        for (archive_path, is_zip) in &staged_archives {
            if is_cancelled() { return Err("cancelled".into()); }
            let extract_status = if *is_zip {
                #[cfg(windows)]
                { hide_console_window(&mut Command::new("tar.exe")).args(["-xf"]).arg(archive_path).arg("-C").arg(&extract_dir).stdin(Stdio::null()).status() }
                #[cfg(not(windows))]
                { hide_console_window(&mut Command::new("unzip")).args(["-o", "-q"]).arg(archive_path).arg("-d").arg(&extract_dir).stdin(Stdio::null()).status() }
            } else {
                hide_console_window(&mut Command::new("tar")).args(["-xzf"]).arg(archive_path).arg("-C").arg(&extract_dir).stdin(Stdio::null()).status()
            };
            match extract_status {
                Ok(st) if st.success() => {}
                Ok(st) => return Err(format!("extract exited with status {:?}", st.code())),
                Err(e) => return Err(format!("failed to extract archive: {e}")),
            }
        }
        // Atomic swap with rollback so extraction failures or cancellation never destroy an existing working runtime.
        let backup_dir = runtime_dir.with_file_name(format!("llama.cpp.backup-{}", new_id()));
        let had_existing = runtime_dir.exists();
        if had_existing {
            fs::rename(&runtime_dir, &backup_dir)
                .map_err(|e| format!("failed to move previous runtime dir aside: {e}"))?;
        }
        if let Err(e) = fs::rename(&extract_dir, &runtime_dir) {
            if had_existing {
                let _ = fs::rename(&backup_dir, &runtime_dir);
            }
            return Err(format!("failed to activate extracted runtime dir {}: {e}", runtime_dir.display()));
        }
        if had_existing {
            let _ = fs::remove_dir_all(&backup_dir);
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging_dir);
    staged_res?;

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
    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| format!("failed to serialize runtime-meta.json: {e}"))?;
    fs::write(&meta_path, meta_bytes).map_err(|e| format!("failed to write {}: {e}", meta_path.display()))?;
    Ok((bin_path, variant))
}

/// Remove a managed engine runtime directory cleanly and return updated engine status.
pub fn remove_managed_engine_runtime(engine: &str) -> Result<Value, String> {
    let canonical = canonical_managed_engine(engine)
        .ok_or_else(|| format!("engine '{engine}' does not have a managed runtime directory"))?;
    let runtime_dir = managed_engine_runtime_dir(canonical);
    if runtime_dir.exists() {
        fs::remove_dir_all(&runtime_dir)
            .map_err(|e| format!("failed to remove managed runtime {}: {e}", runtime_dir.display()))?;
    }
    Ok(probe_engine_status(canonical))
}

fn install_managed_python_venv_engine(canonical: &str, package: &str) -> Result<(String, std::process::Output), String> {
    let runtime_dir = managed_engine_runtime_dir(canonical);
    let venv_dir = runtime_dir.join("venv");
    fs::create_dir_all(&runtime_dir)
        .map_err(|e| format!("failed to create runtime dir {}: {e}", runtime_dir.display()))?;
    let venv_bin = |name: &str| {
        if cfg!(windows) { venv_dir.join("Scripts").join(format!("{name}.exe")) } else { venv_dir.join("bin").join(name) }
    };
    let ensure_venv = |bin: &Path, args: &[&str], label: &str| -> Result<(), String> {
        if venv_dir.exists() { return Ok(()); }
        let st = hide_console_window(&mut Command::new(bin)).args(args).arg(&venv_dir).stdin(Stdio::null()).status()
            .map_err(|e| format!("failed to create venv via {label}: {e}"))?;
        if !st.success() { return Err(format!("{label} venv exited with {:?}", st.code())); }
        Ok(())
    };
    if let Some(uv) = find_binary_on_path("uv") {
        ensure_venv(&uv, &["venv"], "uv")?;
        let venv_python = venv_bin("python");
        let out = hide_console_window(&mut Command::new(&uv)).args(["pip", "install", "--python"]).arg(&venv_python).arg(package).output()
            .map_err(|e| format!("failed to execute uv pip install: {e}"))?;
        return Ok((format!("uv pip install --python {} {package}", venv_python.display()), out));
    }
    let py = find_binary_on_path("python3").or_else(|| find_binary_on_path("python"))
        .ok_or_else(|| "python3 not found on PATH".to_string())?;
    ensure_venv(&py, &["-m", "venv"], "python3")?;
    let venv_pip = venv_bin("pip");
    let out = hide_console_window(&mut Command::new(&venv_pip)).args(["install", package]).output()
        .map_err(|e| format!("failed to execute venv pip install: {e}"))?;
    Ok((format!("{} install {package}", venv_pip.display()), out))
}

fn setup_response(canonical: &str, ready: bool, attempted_install: bool, status: Value, steps: &[String], message: String, error: Option<String>) -> Value {
    let mut val = json!({"engine": canonical, "ready": ready, "installed": ready, "attemptedInstall": attempted_install, "status": status, "steps": steps, "message": message});
    if let Some(err) = error { val["error"] = json!(err); }
    val
}

fn setup_cmd_response(canonical: &str, cmd_str: String, out: std::process::Output, steps: &[String]) -> Value {
    let post = probe_engine_status(canonical);
    let post_ready = post["ready"].as_bool().unwrap_or(false);
    let msg = post["message"].as_str().unwrap_or("install command finished").to_string();
    let mut val = setup_response(canonical, post_ready, true, post, steps, msg, None);
    val["command"] = json!(cmd_str);
    val["exitCode"] = json!(out.status.code());
    val["stdout"] = json!(String::from_utf8_lossy(&out.stdout).chars().take(1_000).collect::<String>());
    val["stderr"] = json!(String::from_utf8_lossy(&out.stderr).chars().take(1_000).collect::<String>());
    val
}

pub fn run_engine_setup_with_opt_in_and_variant(engine: &str, opt_in_install: bool, variant: Option<&str>) -> Value {
    let probed = probe_engine_status(engine);
    let canonical = probed["engine"].as_str().unwrap_or(engine).to_string();
    let ready = probed["ready"].as_bool().unwrap_or(false);
    let requested_variant = variant.map(str::trim).filter(|s| !s.is_empty());
    if ready && !wants_llama_variant_switch(&canonical, opt_in_install, requested_variant, &probed) {
        let msg = probed["message"].as_str().unwrap_or("engine ready").to_string();
        return setup_response(&canonical, true, false, probed, &[], msg, None);
    }
    let runtime_dir = managed_engine_runtime_dir(&canonical);
    let (steps, auto_cmd): (Vec<String>, Option<(&str, &[&str])>) = match canonical.as_str() {
        "llama.cpp" => (vec![format!("Download official llama.cpp release ({LLAMA_CPP_RELEASE_TAG}) into {}", runtime_dir.display()), "Verify installation: llama-server --version".into()], None),
        "ollama" if std::env::consts::OS == "macos" => (vec!["Install Ollama via Homebrew: brew install ollama".into(), "Start daemon: ollama serve".into()], Some(("brew", &["install", "ollama"]))),
        "ollama" => (vec!["Install Ollama: curl -fsSL https://ollama.com/install.sh | sh".into(), "Start daemon: ollama serve".into()], None),
        "vllm" => (vec![format!("Install vLLM into isolated venv: {}", runtime_dir.join("venv").display()), "Verify installation: vllm --help".into()], None),
        "mlx" => (vec![format!("Install MLX-LM into isolated venv: {}", runtime_dir.join("venv").display()), "Verify installation: mlx_lm.server --help".into()], None),
        "lmstudio" => (vec!["Download LM Studio from https://lmstudio.ai/download".into(), "Install `lms` CLI or start LM Studio Local Server on http://127.0.0.1:1234/v1".into()], None),
        _ => (vec!["Unsupported local engine; choose llama.cpp, ollama, vllm, mlx, or lmstudio.".into()], None),
    };
    if opt_in_install {
        if canonical == "llama.cpp" {
            return match install_managed_llama_cpp_runtime_variant(requested_variant) {
                Ok((bin_path, installed_var)) => {
                    let post = probe_engine_status(&canonical);
                    let post_ready = post["ready"].as_bool().unwrap_or(false);
                    let msg = post["message"].as_str().unwrap_or("llama.cpp runtime installed").to_string();
                    let mut val = setup_response(&canonical, post_ready, true, post, &steps, msg, None);
                    val["variant"] = json!(installed_var.id);
                    val["binaryPath"] = json!(bin_path.display().to_string());
                    val["runtimeDir"] = json!(runtime_dir.display().to_string());
                    val
                }
                Err(e) => setup_response(&canonical, false, true, probed, &steps, format!("Managed llama.cpp runtime install failed: {e}"), Some(e)),
            };
        }
        if matches!(canonical.as_str(), "vllm" | "mlx") {
            return match install_managed_python_venv_engine(&canonical, if canonical == "vllm" { "vllm" } else { "mlx-lm" }) {
                Ok((cmd_str, out)) => setup_cmd_response(&canonical, cmd_str, out, &steps),
                Err(e) => setup_response(&canonical, false, true, probed, &steps, format!("Managed {canonical} runtime install failed: {e}"), Some(e)),
            };
        }
        if let Some((bin, cmd_args)) = auto_cmd {
            if let Some(bin_path) = find_binary_on_path(bin) {
                return match hide_console_window(&mut Command::new(&bin_path)).args(cmd_args).output() {
                    Ok(out) => setup_cmd_response(&canonical, format!("{bin} {}", cmd_args.join(" ")), out, &steps),
                    Err(e) => setup_response(&canonical, false, true, probed, &steps, format!("Automatic install via {bin} failed: {e}"), Some(format!("failed to execute {bin}: {e}"))),
                };
            }
        }
    }
    let msg = probed["message"].as_str().unwrap_or("engine not installed").to_string();
    setup_response(&canonical, false, false, probed, &steps, msg, None)
}

/// Model entry declared by a universal model provider plugin in `nola-plugin.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginModelEntrySpec {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default = "default_true")]
    pub tool_calls: bool,
    #[serde(default)]
    pub vision: bool,
}

fn default_true() -> bool {
    true
}

/// Universal model provider declared in a Nola native plugin (`nola-plugin.json` -> `providers`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginModelProviderSpec {
    pub plugin_id: String,
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default)]
    pub models: Vec<PluginModelEntrySpec>,
    #[serde(default = "default_true")]
    pub supports_discovery: bool,
}

fn parse_plugin_model_providers(manifest: &Value, plugin_id: &str, errors: &mut Vec<String>) -> Vec<PluginModelProviderSpec> {
    let Some(arr) = manifest.get("providers").and_then(Value::as_array) else { return Vec::new() };
    let (mut out, mut seen_ids) = (Vec::new(), std::collections::HashSet::new());
    for (idx, raw) in arr.iter().enumerate() {
        if !raw.is_object() { errors.push(format!("providers[{idx}]: expected object")); continue; }
        let a = Args(raw);
        let Some(id) = a.str_trimmed("id") else { errors.push(format!("providers[{idx}]: missing non-empty 'id'")); continue; };
        if !seen_ids.insert(id.to_string()) { errors.push(format!("providers[{idx}]: duplicate provider id '{id}'")); continue; }
        let endpoint = a.str_any_trimmed(&["endpoint", "base_url", "baseUrl"]).unwrap_or("");
        if !reqwest::Url::parse(endpoint).ok().is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()) {
            errors.push(format!("provider '{id}': invalid endpoint '{endpoint}' (expected http:// or https:// URL)"));
            continue;
        }
        let raw_proto = a.str_any_trimmed(&["protocol", "wire_protocol", "wireProtocol"]).unwrap_or("chat_completions");
        let Some(parsed_proto) = nola_types::ModelProtocol::parse(raw_proto) else {
            errors.push(format!("provider '{id}': unsupported protocol '{raw_proto}' (expected chat_completions, responses, anthropic, or gemini)"));
            continue;
        };
        if parsed_proto == nola_types::ModelProtocol::AntigravityAcp {
            errors.push(format!("provider '{id}': protocol 'antigravity_acp' is not supported for HTTP provider plugins"));
            continue;
        }
        let mut headers = BTreeMap::new();
        if let Some(hmap) = raw.get("headers").and_then(Value::as_object) {
            for (k, v) in hmap {
                let key = k.trim();
                if let Some(val) = v.as_str().map(str::trim) {
                    if !key.is_empty() && !key.contains(['\r', '\n']) && !val.contains(['\r', '\n']) {
                        headers.insert(key.to_string(), val.to_string());
                    }
                }
            }
        }
        let mut models = Vec::new();
        if let Some(m_arr) = raw.get("models").and_then(Value::as_array) {
            for m in m_arr {
                if let Some(mid) = m.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    models.push(PluginModelEntrySpec { id: mid.to_string(), tool_calls: true, ..Default::default() });
                } else if m.is_object() {
                    let ma = Args(m);
                    let Some(mid) = ma.str_trimmed("id") else { continue };
                    models.push(PluginModelEntrySpec {
                        id: mid.to_string(),
                        display_name: ma.str_any_trimmed(&["display_name", "name"]).map(ToString::to_string),
                        context_window: ma.u64("context_window").or_else(|| ma.u64("contextWindow")).map(|n| n as usize),
                        max_output_tokens: ma.u64("max_output_tokens").or_else(|| ma.u64("maxOutputTokens")).map(|n| n as usize),
                        reasoning: ma.bool("reasoning", false),
                        tool_calls: ma.bool_any(&["tool_calls", "toolCalls"], true),
                        vision: ma.bool("vision", false),
                    });
                }
            }
        }
        out.push(PluginModelProviderSpec {
            plugin_id: plugin_id.to_string(), id: id.to_string(),
            name: a.str_any_trimmed(&["name", "display_name"]).unwrap_or(id).to_string(),
            protocol: parsed_proto.as_str().to_string(), endpoint: endpoint.to_string(),
            api_key_env: a.str_any_trimmed(&["api_key_env", "apiKeyEnv"]).map(ToString::to_string),
            headers, default_model: a.str_any_trimmed(&["default_model", "defaultModel"]).map(ToString::to_string),
            models, supports_discovery: a.bool_any(&["supports_discovery", "supportsDiscovery"], true),
        });
    }
    out
}

pub fn list_plugin_model_providers(store: &Store, workspace_root: &Path) -> Vec<PluginModelProviderSpec> {
    let mut providers = reconcile_enabled_plugins(store, workspace_root).providers;
    if let Ok(records) = store.list_module_records::<PluginRecord>(KIND_PLUGIN) {
        for rec in records {
            if let Ok(b) = bundle::Bundle::load(store, &rec.id) {
                providers.retain(|p| p.plugin_id != rec.id);
                if rec.enabled { providers.extend(b.providers); }
            }
        }
    }
    let mut seen: std::collections::HashSet<(String, String)> = providers.iter().map(|p| (p.plugin_id.clone(), p.id.clone())).collect();
    if let Ok(records) = store.list_module_records::<PluginRecord>(KIND_PLUGIN) {
        for rec in records.into_iter().filter(|r| r.enabled) {
            if bundle::Bundle::load(store, &rec.id).is_ok() { continue; }
            if let Some(manifest) = resolve_plugin_dir_for_id(store, workspace_root, &rec.id).and_then(|d| read_json_file(&d.join("nola-plugin.json"))) {
                let mut errs = Vec::new();
                for p in parse_plugin_model_providers(&manifest, &rec.id, &mut errs) {
                    if seen.insert((p.plugin_id.clone(), p.id.clone())) { providers.push(p); }
                }
            }
        }
    }
    providers.sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id).then_with(|| a.id.cmp(&b.id)));
    providers
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginRuntimeSummary {
    pub enabled_plugins: Vec<Value>,
    pub mcp_servers: Vec<McpServerConfig>,
    pub skill_dirs: Vec<PathBuf>,
    pub pages: Vec<Value>,
    pub providers: Vec<PluginModelProviderSpec>,
    pub errors: Vec<String>,
}

fn sanitize_plugin_dir_name(raw: &str) -> String {
    raw.replace('/', "-").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect::<String>().trim_matches('-').to_string()
}

fn augmented_node_path(bin: &Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = bin.parent().map(Path::to_path_buf).into_iter().collect();
    if let Some(node_dir) = find_binary_on_path("node").and_then(|p| p.parent().map(Path::to_path_buf)) {
        if !dirs.contains(&node_dir) { dirs.push(node_dir); }
    }
    if let Some(existing) = std::env::var_os("PATH") { dirs.extend(std::env::split_paths(&existing)); }
    std::env::join_paths(dirs).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

fn plugin_staging_root(store: &Store, workspace_root: &Path) -> Result<PathBuf, String> {
    let base = store.database_path().ok().flatten()
        .map(|p| p.with_extension("plugins").join("staged"))
        .unwrap_or_else(|| workspace_root.join(".nola/plugins/.staged"));
    fs::create_dir_all(&base).map_err(|e| format!("failed to create plugin staging root: {e}"))?;
    Ok(base)
}

fn stage_plugin_directory(src_dir: &Path, dest_dir: &Path) -> Result<(usize, String), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("failed to create plugin dir: {e}"))?;
    let source_root = src_dir.canonicalize().map_err(|e| e.to_string())?;
    let (mut total_bytes, mut stack, mut files) = (0u64, vec![source_root.clone()], Vec::new());
    while let Some(cur) = stack.pop() {
        for entry in fs::read_dir(&cur).map_err(|e| format!("failed reading plugin source: {e}"))?.flatten() {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| format!("failed reading entry metadata: {e}"))?;
            if meta.file_type().is_symlink() { continue; }
            if meta.is_dir() {
                if !path.file_name().and_then(|s| s.to_str()).is_some_and(|n| matches!(n, ".git" | "node_modules")) && Some(path.as_path()) != dest_dir.parent() {
                    stack.push(path);
                }
            } else if meta.is_file() {
                if files.len() >= MAX_PLUGIN_STAGED_FILES { return Err(format!("plugin exceeds maximum of {MAX_PLUGIN_STAGED_FILES} files")); }
                if meta.len() > MAX_PLUGIN_STAGED_FILE_BYTES {
                    return Err(format!("plugin file '{}' exceeds {} MiB limit", path.display(), MAX_PLUGIN_STAGED_FILE_BYTES / (1024 * 1024)));
                }
                total_bytes = total_bytes.saturating_add(meta.len());
                if total_bytes > MAX_PLUGIN_STAGED_TOTAL_BYTES {
                    return Err(format!("plugin exceeds maximum total size of {} MiB", MAX_PLUGIN_STAGED_TOTAL_BYTES / (1024 * 1024)));
                }
                let rel = path.strip_prefix(&source_root).map_err(|_| "plugin file escaped source directory".to_string())?.to_path_buf();
                if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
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
        if !path_within_workspace(dest_dir, &target) { return Err(format!("plugin path '{}' escapes destination", rel.display())); }
        if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(|e| format!("failed creating dir: {e}"))?; }
        let bytes = fs::read(abs).map_err(|e| format!("failed reading plugin file: {e}"))?;
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        hasher.update(&bytes);
        fs::write(&target, &bytes).map_err(|e| format!("failed writing staged plugin file: {e}"))?;
    }
    Ok((files.len(), hex::encode(hasher.finalize())))
}

fn validate_plugin_entry_rel(src_dir: &Path, entry_rel: &str) -> Result<PathBuf, String> {
    let trimmed = entry_rel.trim();
    let normalized = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let rel = validate_normal_rel_path(normalized, || {
        format!("unsafe plugin entry_path '{entry_rel}': must be a relative path with normal segments only")
    })?;
    let cur = reject_symlink_components(src_dir, rel, |_| {
        format!("unsafe plugin entry_path '{entry_rel}': symlink component rejected")
    })?;
    if !path_within_workspace(src_dir, &cur) {
        return Err(format!("unsafe plugin entry_path '{entry_rel}': escapes plugin directory"));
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
    hide_console_window(&mut command);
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

fn clone_git_plugin_source(store: &Store, workspace_root: &Path, url_str: &str) -> Result<(PathBuf, String), String> {
    if url_str.starts_with('-') { return Err("invalid plugin URL: must not start with '-'".into()); }
    let parsed = Url::parse(url_str).map_err(|e| format!("invalid plugin URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("unsupported plugin URL scheme '{}': only http:// and https:// are allowed", parsed.scheme()));
    }
    nola_tools::web::resolve_and_validate_public_url(url_str).map_err(|e| format!("plugin URL blocked by SSRF guard: {e}"))?;
    let repo_hint = parsed.path_segments().and_then(|s| s.filter(|p| !p.is_empty()).next_back())
        .map(|s| sanitize_plugin_dir_name(s.strip_suffix(".git").unwrap_or(s))).filter(|s| !s.is_empty()).unwrap_or_else(|| "git-plugin".into());
    let git_bin = find_binary_on_path("git").ok_or_else(|| "git is not installed on PATH; install git to clone plugin repositories".to_string())?;
    let clone_dir = plugin_staging_root(store, workspace_root)?.join(format!("_clone_{repo_hint}_{}", new_id()));
    let out = hide_console_window(&mut Command::new(git_bin))
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c", "http.followRedirects=false",
            "-c", "protocol.file.allow=never",
            "clone", "--depth", "1", "--", url_str,
        ])
        .arg(&clone_dir)
        .output()
        .map_err(|e| format!("failed to invoke git clone: {e}"))?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&clone_dir);
        return Err(format!("git clone failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok((clone_dir, repo_hint))
}

fn fetch_npm_plugin_source(store: &Store, workspace_root: &Path, raw_spec: &str) -> Result<(PathBuf, String), String> {
    let spec = raw_spec.trim().strip_prefix("npm:").unwrap_or(raw_spec.trim()).trim();
    if spec.is_empty() || spec.starts_with('-') || spec.contains("..")
        || spec.chars().any(|c| c.is_whitespace() || !(c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '.' | '_' | '-' | '+' | '~' | '^')))
    { return Err(format!("invalid npm plugin package spec '{raw_spec}'")); }
    let pkg_base = spec.rfind('@').filter(|i| *i > 0).map_or(spec, |i| &spec[..i]);
    let pkg_hint = sanitize_plugin_dir_name(pkg_base);
    if pkg_hint.is_empty() { return Err(format!("could not derive plugin name from '{raw_spec}'")); }

    let work_dir = plugin_staging_root(store, workspace_root)?.join(format!("_npm_{pkg_hint}_{}", new_id()));
    let (pack_dir, extract_dir) = (work_dir.join("pack"), work_dir.join("extract"));
    fs::create_dir_all(&pack_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
    let cleanup = |err: String| -> Result<(PathBuf, String), String> { let _ = fs::remove_dir_all(&work_dir); Err(err) };

    let tgz_path: PathBuf = if let Some(npm_bin) = find_binary_on_path("npm") {
        let out = hide_console_window(&mut Command::new(&npm_bin)).env("PATH", augmented_node_path(&npm_bin))
            .current_dir(&pack_dir).args(["pack", "--silent", "--", spec]).output().map_err(|e| format!("failed to run npm pack: {e}"))?;
        if !out.status.success() { return cleanup(format!("npm pack '{spec}' failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim())); }
        match fs::read_dir(&pack_dir).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().and_then(|e| e.to_str()) == Some("tgz"))) {
            Some(p) => p,
            None => return cleanup(format!("npm pack '{spec}' produced no tarball")),
        }
    } else {
        let (pkg_name, ver) = spec.rfind('@').filter(|i| *i > 0).map_or((spec, "latest"), |i| (&spec[..i], &spec[i + 1..]));
        let is_scoped = pkg_name.starts_with('@');
        let meta_url = if is_scoped { format!("https://registry.npmjs.org/{}", pkg_name.replace('/', "%2f")) } else { format!("https://registry.npmjs.org/{pkg_name}/{ver}") };
        let pinned_get = |raw_url: &str, timeout_secs: u64, max_bytes: u64| -> Result<Vec<u8>, String> {
            let (parsed, host, addrs) = nola_tools::web::resolve_and_validate_public_url(raw_url)
                .map_err(|e| format!("npm URL blocked by SSRF guard: {e}"))?;
            let client = reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(timeout_secs))
                .resolve_to_addrs(&host, &addrs)
                .user_agent("Nola/2.0")
                .build()
                .map_err(|e| format!("npm HTTP client failed: {e}"))?;
            let resp = client.get(parsed).send().map_err(|e| format!("npm HTTP request failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("npm HTTP {} for '{raw_url}'", resp.status().as_u16()));
            }
            let mut buf = Vec::new();
            resp.take(max_bytes.saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|e| format!("failed reading npm HTTP body: {e}"))?;
            if buf.len() as u64 > max_bytes {
                return Err(format!("npm download exceeded {max_bytes} byte limit"));
            }
            Ok(buf)
        };
        let meta_bytes = match pinned_get(&meta_url, 30, 8 * 1024 * 1024) {
            Ok(b) => b,
            Err(e) => return cleanup(format!("npm registry lookup failed for '{spec}': {e}")),
        };
        let meta_json: Value = match serde_json::from_slice(&meta_bytes) {
            Ok(v) => v,
            Err(e) => return cleanup(format!("invalid npm registry metadata: {e}")),
        };
        let tarball_url = if is_scoped {
            let rv = meta_json.get("dist-tags").and_then(|t| t.get(ver)).and_then(Value::as_str).unwrap_or(ver);
            meta_json.get("versions").and_then(|v| v.get(rv)).and_then(|v| v.pointer("/dist/tarball")).and_then(Value::as_str)
        } else { meta_json.pointer("/dist/tarball").and_then(Value::as_str) };
        let Some(tarball_url) = tarball_url else { return cleanup(format!("npm package '{spec}' has no dist.tarball URL")); };
        let tgz_bytes = match pinned_get(tarball_url, 60, 64 * 1024 * 1024) {
            Ok(b) => b,
            Err(e) => return cleanup(format!("failed to download npm tarball for '{spec}': {e}")),
        };
        let tgz = pack_dir.join("package.tgz");
        if let Err(e) = fs::write(&tgz, &tgz_bytes) {
            return cleanup(format!("failed to write npm tarball: {e}"));
        }
        tgz
    };

    let tar_bin = find_binary_on_path("tar").ok_or_else(|| "tar is not available on PATH to unpack plugin tarball".to_string())?;
    let unpack = hide_console_window(&mut Command::new(tar_bin)).args(["-xzf"]).arg(&tgz_path).args(["-C"]).arg(&extract_dir)
        .output().map_err(|e| format!("failed to unpack plugin tarball: {e}"))?;
    if !unpack.status.success() { return cleanup(format!("failed to unpack plugin tarball: {}", String::from_utf8_lossy(&unpack.stderr).trim())); }
    let pkg_dir = extract_dir.join("package");
    Ok((if pkg_dir.is_dir() { pkg_dir } else { extract_dir }, pkg_hint))
}

fn read_optional_manifest(path: &Path, label: &str) -> Result<Option<Value>, String> {
    if !path.is_file() { return Ok(None); }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("plugin missing readable {label} at '{}': {e}", path.display()))?;
    serde_json::from_str(&raw).map(Some).map_err(|e| format!("invalid {label}: {e}"))
}

fn discover_ecosystem_manifest(dir: &Path, fallback_id: Option<&str>) -> Option<Value> {
    for rel in [
        ".claude-plugin/plugin.json",
        ".cursor-plugin/plugin.json",
        ".antigravity-plugin/plugin.json",
    ] {
        if let Some(val) = read_json_file(&dir.join(rel)) {
            return Some(val);
        }
    }
    let has_assets = dir.join("skills").is_dir()
        || dir.join("mcp.json").is_file()
        || dir.join(".mcp.json").is_file()
        || dir.join("mcp_config.json").is_file();
    if has_assets {
        let name = fallback_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| dir.file_name().and_then(|s| s.to_str()))
            .unwrap_or("plugin");
        return Some(json!({ "id": name, "name": name, "version": "0.1.0" }));
    }
    None
}

fn normalize_git_shorthand(source: &str) -> Option<String> {
    let rest = source
        .strip_prefix("github:")
        .or_else(|| source.strip_prefix("gh:"))?
        .trim()
        .trim_start_matches('/');
    let repo_part = rest.split('#').next().unwrap_or(rest).trim();
    let mut segs = repo_part.split('/').filter(|s| !s.is_empty());
    let owner = segs.next()?;
    let repo = segs.next()?.trim_end_matches(".git");
    if segs.next().is_some()
        || !owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        || !repo.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return None;
    }
    Some(format!("https://github.com/{owner}/{repo}.git"))
}

fn install_staged_plugin_dir(
    store: &Store, workspace_root: &Path, rt_in: &str, prof_in: &str, src_dir: &Path,
    explicit_manifest_path: Option<&Path>, origin_source: Option<&str>, fallback_id: Option<&str>, expected_id: Option<&str>,
) -> Result<PluginRecord, String> {
    let nola_manifest_path = explicit_manifest_path.map(Path::to_path_buf).unwrap_or_else(|| src_dir.join("nola-plugin.json"));
    let nola_manifest = read_optional_manifest(&nola_manifest_path, "nola-plugin.json")?;
    let pkg_manifest = read_optional_manifest(&src_dir.join("package.json"), "package.json")?;
    let eco_manifest = if nola_manifest.is_none() && pkg_manifest.is_none() {
        discover_ecosystem_manifest(src_dir, fallback_id)
    } else {
        None
    };
    let Some(primary_manifest) = nola_manifest.as_ref().or(pkg_manifest.as_ref()).or(eco_manifest.as_ref()) else {
        return Err(format!("plugin directory '{}' must contain nola-plugin.json, package.json, or standard plugin skills/MCP files", src_dir.display()));
    };
    let rt_detected: String = if rt_in.trim().is_empty() || rt_in.eq_ignore_ascii_case("auto") {
        if let Some(explicit_rt) = nola_manifest.as_ref().and_then(|m| m.get("runtime").and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty()) {
            explicit_rt.to_string()
        } else if nola_manifest.is_none() && pkg_manifest.as_ref().is_some_and(is_dsh_cordis_package) {
            "dsh".to_string()
        } else if nola_manifest.is_none() && pkg_manifest.as_ref().is_some_and(|p| p.get("pi").is_some()) {
            "pi".to_string()
        } else {
            "nola".to_string()
        }
    } else {
        rt_in.trim().to_string()
    };
    let rt = rt_detected.as_str();
    let prof_resolved = if prof_in.trim().is_empty() || rt_in.eq_ignore_ascii_case("auto") {
        match rt {
            "pi" => "pi",
            "dsh" => "web",
            _ => "native",
        }
    } else {
        let p = prof_in.trim();
        if rt == "dsh" && p == "tui" { "terminal" } else { p }
    };
    let prof = prof_resolved;

    let raw_id = nola_manifest.as_ref().and_then(|m| m.get("id").or_else(|| m.get("name")).and_then(Value::as_str)).filter(|s| !s.trim().is_empty())
        .or_else(|| pkg_manifest.as_ref().and_then(|m| m.get("name").and_then(Value::as_str)).filter(|s| !s.trim().is_empty()))
        .or(fallback_id)
        .or_else(|| src_dir.file_name().and_then(|s| s.to_str()))
        .unwrap_or("plugin");
    let safe_name = sanitize_plugin_dir_name(raw_id);
    if expected_id.is_some_and(|id| id != safe_name) { return Err("plugin_scope_mismatch".into()); }
    if safe_name.is_empty() { return Err("could not derive valid plugin directory name".into()); }

    if let Some(existing) = store.get_module_record::<PluginRecord>(KIND_PLUGIN, &safe_name).map_err(|e| e.to_string())? {
        if existing.capabilities.iter().any(|cap| {
            cap.strip_prefix("runtime:").is_some_and(|old| old != rt)
                || cap.strip_prefix("profile:").is_some_and(|old| old != prof)
        }) {
            return Err("plugin identifier belongs to another profile".into());
        }
    }

    let entry_rel = nola_manifest.as_ref().and_then(|m| m["entry_path"].as_str()).unwrap_or("").trim().to_string();
    let validated_entry_rel = (!entry_rel.is_empty()).then(|| validate_plugin_entry_rel(src_dir, &entry_rel)).transpose()?;
    if let Some(expected_sha) = nola_manifest.as_ref().and_then(|m| m["sha256"].as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        let target_to_hash = validated_entry_rel.as_ref().map(|rel| src_dir.join(rel)).unwrap_or_else(|| nola_manifest_path.clone());
        let bytes = fs::read(&target_to_hash).map_err(|e| format!("failed to read plugin file for sha256 check: {e}"))?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected_sha) {
            return Err(format!("plugin SHA-256 digest mismatch: expected {expected_sha}, got {actual}"));
        }
    }

    let workspace = workspace_root.canonicalize().map_err(|e| e.to_string())?;
    let dest_dir = workspace.join(".nola/plugins").join(&safe_name);
    if !path_within_workspace(&workspace, &dest_dir) { return Err("invalid plugin staging directory".into()); }

    let bundle = bundle::Bundle::parse(nola_manifest.as_ref().unwrap_or(&Value::Null), &safe_name, src_dir, &dest_dir)?;
    bundle::preflight(store, &safe_name, &bundle)?;
    let previous = store.get_module_record::<PluginRecord>(KIND_PLUGIN, &safe_name).map_err(|e| e.to_string())?;
    if dest_dir.exists() && !previous.as_ref().is_some_and(|r| Path::new(&r.entry_path).starts_with(&dest_dir)
        && r.capabilities.iter().any(|cap| cap.starts_with("sha256:"))) {
        return Err("plugin_directory_conflict".into());
    }
    if src_dir.canonicalize().ok().as_ref() == Some(&dest_dir) { return Err("plugin_source_is_destination".into()); }
    let mut staging = bundle::Staging::new(src_dir, &dest_dir)?;
    let bundle_sha = staging.digest.clone();

    let mut tools = PluginRuntimeSummary::default();
    collect_plugin_tools(primary_manifest, &safe_name, &dest_dir, &mut tools);
    if !tools.errors.is_empty() { return Err(tools.errors.join(", ")); }
    bundle.validate_servers(&tools.mcp_servers)?;
    let skill_dirs = tools.skill_dirs.clone();

    if pkg_manifest.as_ref().and_then(|p| p.get("dependencies")).and_then(Value::as_object).is_some_and(|m| !m.is_empty())
        && !dest_dir.join("node_modules").exists()
    {
        if let Some(npm) = find_binary_on_path("npm") {
            let mut npm_cmd = Command::new(&npm);
            let _ = nola_tools::RuntimeManager::apply_to_command(
                &mut npm_cmd,
                &nola_tools::RuntimeEnvironmentSpec::plugin_dedicated(&safe_name, Some(dest_dir.clone())),
            );
            let _ = hide_console_window(&mut npm_cmd)
                .args(["install", "--omit=dev", "--no-audit", "--no-fund", "--ignore-scripts"])
                .current_dir(&dest_dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }

    let name = nola_manifest.as_ref().and_then(|m| m["name"].as_str())
        .or_else(|| pkg_manifest.as_ref().and_then(|m| m.pointer("/dsh/displayName").or_else(|| m.get("displayName")).or_else(|| m.get("name")).and_then(Value::as_str)))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&safe_name)
        .to_string();
    let version = primary_manifest["version"].as_str().unwrap_or("0.1.0").to_string();
    let mut capabilities: Vec<String> = nola_manifest.as_ref().map(|m| Args(m).str_list("capabilities")).unwrap_or_default();
    capabilities.retain(|c| !["source:", "sha256:", "profile:", "runtime:", "harness_registered:", "harness_remove:"].iter().any(|prefix| c.starts_with(prefix)));
    for cap in [format!("runtime:{rt}"), format!("profile:{prof}")] {
        if !capabilities.contains(&cap) { capabilities.push(cap); }
    }
    capabilities.push(format!("sha256:{bundle_sha}"));
    if let Some(orig) = origin_source.filter(|s| !s.trim().is_empty()) {
        capabilities.push(format!("source:{orig}"));
    }

    if nola_manifest.is_none() && pkg_manifest.is_some() && rt == "dsh" {
        let pkg_name = pkg_manifest.as_ref().and_then(|m| m["name"].as_str()).filter(|n| !n.is_empty() && !n.starts_with('-')).unwrap_or(&safe_name);
        capabilities.push(format!("harness_remove:{pkg_name}"));
        capabilities.push("native_compat:true".to_string());
        if find_binary_on_path("dsh").is_some() {
            let install_arg = origin_source.filter(|s| is_git_http_url(s)).map(ToString::to_string)
                .unwrap_or_else(|| dest_dir.to_string_lossy().into_owned());
            if run_harness_package_manager(store, rt, prof, true, &install_arg).is_ok() {
                capabilities.push("harness_registered:true".to_string());
            }
        }
    }

    let prefix = format!("plugin:{safe_name}:");
    for server in &mut tools.mcp_servers {
        if !server.id.starts_with(&prefix) { server.id = format!("{prefix}{}", server.id); }
    }
    let installed_tools = InstalledPluginTools { workspace, bundle: format!("sha256:{bundle_sha}"), servers: tools.mcp_servers, skill_dirs };
    let entry_path = if !entry_rel.is_empty() {
        dest_dir.join(&entry_rel)
    } else if nola_manifest.is_some() {
        dest_dir.join("nola-plugin.json")
    } else if pkg_manifest.is_some() {
        dest_dir.join("package.json")
    } else {
        dest_dir.clone()
    }.display().to_string();
    let rec = PluginRecord {
        id: safe_name, name, version, entry_path,
        enabled: previous.map(|r| r.enabled).or_else(|| nola_manifest.as_ref().and_then(|m| m["enabled"].as_bool())).unwrap_or(true),
        capabilities,
    };
    let retired = store.with_write_tx(|tx| {
        let retired = bundle::install(tx, &rec, &installed_tools, &bundle)?;
        tx.put_module_record(KIND_PLUGIN_TOOLS, &rec.id, &installed_tools)?;
        tx.put_module_record(KIND_PLUGIN, &rec.id, &rec)?;
        Ok(retired)
    }).map_err(|e| e.to_string())?;
    staging.commit();
    bundle::revoke(store, retired).map_err(|e| e.to_string())?;
    Ok(rec)
}

pub fn install_plugin_package(
    store: &Store, workspace_root: &Path, runtime: &str, profile: &str, source: &str,
) -> Result<PluginRecord, String> {
    install_checked(store, workspace_root, runtime, profile, source, None)
}

pub fn update_plugin_package(store: &Store, workspace_root: &Path, id: &str) -> Result<PluginRecord, String> {
    let rec = store.get_module_record::<PluginRecord>(KIND_PLUGIN, id).map_err(|e| e.to_string())?.ok_or("plugin_not_registered")?;
    let field = |prefix: &str| rec.capabilities.iter().find_map(|cap| cap.strip_prefix(prefix)).ok_or("plugin_source_missing");
    let source = field("source:")?;
    if Path::new(source).is_absolute() && !Path::new(source).exists() { return Err("plugin_source_missing".into()); }
    install_checked(store, workspace_root, field("runtime:")?, field("profile:")?, source, Some(id))
}

fn install_checked(store: &Store, workspace_root: &Path, runtime: &str, profile: &str, source: &str, expected_id: Option<&str>) -> Result<PluginRecord,String> {
    let src_trimmed = source.trim();
    if src_trimmed.is_empty() { return Err("plugin source must not be empty".into()); }
    let rt_raw = runtime.trim();
    let rt = if rt_raw.is_empty() || rt_raw.eq_ignore_ascii_case("auto") { "auto" } else { rt_raw };
    let prof = if rt == "auto" {
        ""
    } else if profile.trim().is_empty() {
        match rt {
            "pi" => "pi",
            "dsh" => "web",
            _ => "native",
        }
    } else {
        profile.trim()
    };
    let prof = if rt == "dsh" && prof == "tui" { "terminal" } else { prof };

    let normalized_git = normalize_git_shorthand(src_trimmed);
    if src_trimmed.contains("://") || normalized_git.is_some() {
        let git_url = normalized_git.as_deref().unwrap_or(src_trimmed);
        let (cloned_dir, repo_hint) = clone_git_plugin_source(store, workspace_root, git_url)?;
        let res = install_staged_plugin_dir(store, workspace_root, rt, prof, &cloned_dir, None, Some(src_trimmed), Some(&repo_hint), expected_id);
        let _ = fs::remove_dir_all(&cloned_dir);
        return res;
    }

    let raw_src_path = Path::new(src_trimmed);
    let src_path = if raw_src_path.is_absolute() {
        raw_src_path.to_path_buf()
    } else {
        workspace_root.join(raw_src_path)
    };
    if src_path.is_file() {
        let parent = src_path.parent().ok_or_else(|| "plugin manifest has no parent directory".to_string())?;
        return install_staged_plugin_dir(store, workspace_root, rt, prof, parent, Some(&src_path), Some(src_trimmed), None, expected_id);
    }
    if src_path.is_dir() {
        return install_staged_plugin_dir(store, workspace_root, rt, prof, &src_path, None, Some(src_trimmed), None, expected_id);
    }
    if src_trimmed.starts_with('-') {
        return Err(format!("invalid plugin source '{src_trimmed}': package source must not start with '-'"));
    }

    // Native direct npm package staging — works without requiring external `pi` or `dsh` CLI.
    match fetch_npm_plugin_source(store, workspace_root, src_trimmed) {
        Ok((unpacked_dir, pkg_hint)) => {
            let res = install_staged_plugin_dir(
                store,
                workspace_root,
                rt,
                prof,
                &unpacked_dir,
                None,
                Some(src_trimmed),
                Some(&pkg_hint),
                expected_id,
            );
            if let Some(work_root) = unpacked_dir.parent().and_then(|p| p.parent()) {
                if work_root.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("_npm_")) {
                    let _ = fs::remove_dir_all(work_root);
                }
            }
            return res;
        }
        Err(npm_err) => {
            if expected_id.is_none() && find_binary_on_path(rt).is_some() {
                let capabilities = vec![format!("runtime:{rt}"), format!("profile:{prof}"), "harness_registered:true".into()];
                run_harness_package_manager(store, rt, prof, true, src_trimmed)?;
                let rec = PluginRecord {
                    id: format!("harness:{rt}:{prof}:{src_trimmed}"),
                    name: src_trimmed.to_owned(), version: "0.1.0".into(), entry_path: String::new(), enabled: true, capabilities,
                };
                store.put_module_record(KIND_PLUGIN, &rec.id, &rec).map_err(|e| e.to_string())?;
                return Ok(rec);
            }
            return Err(npm_err);
        }
    }
}

/// Remove only the package staged by this workspace's installer. Registered
/// external entry paths remain owned by their source directory.
pub fn remove_plugin_package(suite: &ModulesSuite, id: &str) -> Result<bool, nola_store::StoreError> {
    suite.store.with_write_tx(|tx| bundle::check_remove(tx, id))?;
    if let Some(record) = suite.get_record::<PluginRecord>(KIND_PLUGIN, id)? {
        let scope = |prefix: &str| record.capabilities.iter().find_map(|item| item.strip_prefix(prefix));
        let harness_registered = record.entry_path.is_empty()
            || record.capabilities.iter().any(|c| c == "harness_registered:true");
        if harness_registered {
            if let (Some(runtime), Some(profile)) = (scope("runtime:"), scope("profile:")) {
                if find_binary_on_path(runtime).is_some() {
                    let _ = run_harness_package_manager(
                        &suite.store,
                        runtime,
                        profile,
                        false,
                        scope("harness_remove:").unwrap_or(&record.name),
                    );
                }
            }
        }
    }
    if !id.is_empty() && sanitize_plugin_dir_name(id) == id {
        let mut candidate_roots: Vec<PathBuf> = Vec::new();
        if let Ok(ws) = suite.workspace_root.canonicalize() {
            candidate_roots.push(ws);
        }
        if let Ok(Some(tools)) = suite.store.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, id) {
            if let Ok(ws) = tools.workspace.canonicalize() {
                if !candidate_roots.contains(&ws) { candidate_roots.push(ws); }
            }
        }
        if let Some(record) = suite.get_record::<PluginRecord>(KIND_PLUGIN, id)? {
            if record.capabilities.iter().any(|cap| cap.starts_with("sha256:")) {
                // Also derive workspace root from `<ws>/.nola/plugins/<id>/...` if installed from another workspace.
                let ep = Path::new(&record.entry_path);
                let mut cur = if ep.is_dir() { Some(ep) } else { ep.parent() };
                while let Some(dir) = cur {
                    if dir.file_name().and_then(|s| s.to_str()) == Some(id)
                        && dir.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()) == Some("plugins")
                        && dir.parent().and_then(Path::parent).and_then(|p| p.file_name()).and_then(|s| s.to_str()) == Some(".nola")
                    {
                        if let Some(ws_raw) = dir.parent().and_then(Path::parent).and_then(Path::parent) {
                            if let Ok(ws) = ws_raw.canonicalize() {
                                if !candidate_roots.contains(&ws) { candidate_roots.push(ws); }
                            }
                        }
                        break;
                    }
                    cur = dir.parent();
                }
                for workspace in candidate_roots {
                    let directory = workspace.join(".nola/plugins").join(id);
                    let ep_raw = Path::new(&record.entry_path);
                    let ep_resolved = if ep_raw.is_absolute() { ep_raw.to_path_buf() } else { workspace.join(ep_raw) };
                    if (ep_resolved.starts_with(&directory)
                        || ep_resolved.canonicalize().is_ok_and(|c| c.starts_with(&directory)))
                        && path_within_workspace(&workspace, &directory)
                        && fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir())
                    {
                        fs::remove_dir_all(&directory)?;
                    }
                }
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
    let _ = nola_tools::RuntimeManager::remove_plugin_environment(id);
    let (removed, retired) = suite.store.with_write_tx(|tx| {
        bundle::check_remove(tx, id)?;
        let retired = bundle::discard(tx, id)?;
        tx.delete_module_record(KIND_PLUGIN_TOOLS, id)?;
        Ok((tx.delete_module_record(KIND_PLUGIN, id)?, retired))
    })?;
    bundle::revoke(&suite.store, retired)?;
    Ok(removed)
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

fn expand_plugin_root_placeholders(val: &mut Value, plugin_dir: &str) {
    match val {
        Value::String(s) if s.contains("${CLAUDE_PLUGIN_ROOT}") || s.contains("${PLUGIN_ROOT}") => {
            *s = s.replace("${CLAUDE_PLUGIN_ROOT}", plugin_dir).replace("${PLUGIN_ROOT}", plugin_dir);
        }
        Value::Array(arr) => arr.iter_mut().for_each(|i| expand_plugin_root_placeholders(i, plugin_dir)),
        Value::Object(map) => map.values_mut().for_each(|i| expand_plugin_root_placeholders(i, plugin_dir)),
        _ => {}
    }
}

fn resolve_cordis_backend_entry(dir: &Path, manifest: &Value) -> Option<PathBuf> {
    let raw = ["/exports/./import", "/exports/./default", "/exports/."]
        .iter().find_map(|p| manifest.pointer(p)).or_else(|| manifest.get("main"))
        .and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    let cand = dir.join(raw);
    (cand.is_file() && path_within_workspace(dir, &cand)).then_some(cand)
}

fn ensure_cordis_bridge_script(dir: &Path) -> Option<PathBuf> {
    let p = dir.join(".nola-cordis-bridge.mjs");
    if !fs::read_to_string(&p).ok().is_some_and(|e| e == CORDIS_MCP_BRIDGE_JS) { fs::write(&p, CORDIS_MCP_BRIDGE_JS).ok()?; }
    Some(p)
}

fn collect_plugin_tools(manifest: &Value, id: &str, dir: &Path, summary: &mut PluginRuntimeSummary) {
    let dir_str = dir.to_string_lossy().to_string();
    let plugin_env = nola_tools::RuntimeManager::ensure_plugin_environment(id, Some(dir.to_path_buf())).ok();
    let mut push_mcp = |entry: &Value| {
        let mut expanded = entry.clone();
        expand_plugin_root_placeholders(&mut expanded, &dir_str);
        match parse_plugin_mcp_server(id, &expanded) {
            Ok(mut cfg) if cfg.enabled => {
                if let Some(ref env) = plugin_env {
                    for (k, v) in &env.env_set {
                        cfg.env.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
                if !summary.mcp_servers.iter().any(|e| e.id == cfg.id) { summary.mcp_servers.push(cfg); }
            }
            Ok(_) => {}
            Err(e) => summary.errors.push(e),
        }
    };
    let mut ingest_mcp = |container: &Value| {
        let Some(mcp_val) = container.get("mcp_servers").or_else(|| container.get("mcpServers")).or_else(|| container.get("servers")) else { return };
        match mcp_val {
            Value::Array(arr) => arr.iter().for_each(&mut push_mcp),
            Value::Object(map) => for (key, val) in map {
                let mut merged = val.clone();
                if let Some(obj) = merged.as_object_mut() { obj.entry("name").or_insert_with(|| json!(key)); }
                push_mcp(&merged);
            },
            _ => {}
        }
    };
    ingest_mcp(manifest);
    for f in ["mcp.json", ".mcp.json", "mcp_config.json"] { if let Some(doc) = read_json_file(&dir.join(f)) { ingest_mcp(&doc); } }

    if is_dsh_cordis_package(manifest) {
        if let (Some(entry), Some(node_bin), Some(bridge_path)) = (
            resolve_cordis_backend_entry(dir, manifest), find_binary_on_path("node"), ensure_cordis_bridge_script(dir),
        ) {
            let ws = dir.parent().and_then(Path::parent).and_then(Path::parent)
                .filter(|r| r.join(".nola/plugins").is_dir()).unwrap_or(dir);
            push_mcp(&json!({
                "id": format!("plugin:{id}:cordis"), "name": format!("{id}-cordis"), "transport": "stdio",
                "command": node_bin.to_string_lossy().as_ref(),
                "args": [bridge_path.to_string_lossy().as_ref(), entry.to_string_lossy().as_ref(), ws.to_string_lossy().as_ref()],
                "enabled": true,
            }));
        }
    }

    let mut skill_paths = if manifest.get("skill_dirs").is_some() { Args(manifest).str_list("skill_dirs") } else { Args(manifest).str_list("skills") };
    for ptr in ["/pi/skills", "/dsh/skills"] {
        if let Some(arr) = manifest.pointer(ptr).and_then(Value::as_array) {
            for v in arr.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                if !skill_paths.iter().any(|x| x == v) { skill_paths.push(v.to_string()); }
            }
        } else if let Some(s) = manifest.pointer(ptr).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            if !skill_paths.iter().any(|x| x == s) { skill_paths.push(s.to_string()); }
        }
    }
    for def in ["skills", "skills-shared"] {
        if dir.join(def).is_dir() && !skill_paths.iter().any(|x| x == def) { skill_paths.push(def.into()); }
    }
    for rel in skill_paths {
        let cand = dir.join(&rel);
        if cand.is_dir() && path_within_workspace(dir, &cand) && !summary.skill_dirs.contains(&cand) { summary.skill_dirs.push(cand); }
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

// Runtime authority comes from an explicit installation recorded in Nola's store
// with a verified bundle digest. Reading an arbitrary repository containing a
// plugin manifest must never launch its MCP command.
fn active_plugin_tools(store: &Store, workspace: &Path) -> Result<Vec<InstalledPluginTools>, nola_store::StoreError> {
    let current_root = workspace.canonicalize().ok();
    let mut active = Vec::new();
    for record in store.list_module_records::<PluginRecord>(KIND_PLUGIN)? {
        if !record.enabled { continue; }
        let Some(mut tools) = store.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, &record.id)? else { continue };
        if !record.capabilities.contains(&tools.bundle) { continue; }
        let install_root = if current_root.as_ref().is_some_and(|cur| tools.workspace == *cur) {
            current_root.clone().unwrap()
        } else if let Ok(canon) = tools.workspace.canonicalize() { canon } else { continue };
        let package = install_root.join(".nola/plugins").join(&record.id);
        if !package.is_dir() || !path_within_workspace(&install_root, &package) { continue; }
        tools.skill_dirs.retain(|dir| dir.is_dir() && path_within_workspace(&package, dir));
        if let Some(bundle) = store.get_module_record::<bundle::Bundle>("plugin_bundle", &record.id)? {
            if !bundle.configured && !bundle.settings.is_empty() { tools.servers.clear(); }
        }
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

pub(crate) fn installed_skill_dirs(store: &Store, workspace: &Path) -> Result<Vec<PathBuf>, nola_store::StoreError> {
    Ok(active_plugin_tools(store, workspace)?.into_iter().flat_map(|p| p.skill_dirs).collect())
}

pub fn read_hooks_settings(store: &Store) -> (bool, bool) {
    let settings = store.get_kv("agent_settings").ok().flatten().unwrap_or(Value::Null);
    let read_kv_bool = |key: &str| {
        store.get_kv(key).ok().flatten().and_then(|raw| {
            nola_store::db::unwrap_product_setting_value(&raw).and_then(|i| i.as_bool().or_else(|| i.get("value").and_then(Value::as_bool)))
        })
    };
    let hooks = settings.get("hooks_enabled").and_then(Value::as_bool)
        .or_else(|| read_kv_bool("product_setting:assistant.hooks.enabled")).or_else(|| read_kv_bool("assistant.hooks.enabled")).unwrap_or(false);
    let plugin_hooks = settings.get("plugin_hooks_enabled").and_then(Value::as_bool)
        .or_else(|| read_kv_bool("product_setting:assistant.hooks.plugin_enabled")).or_else(|| read_kv_bool("assistant.hooks.plugin_enabled")).unwrap_or(false);
    (hooks, plugin_hooks)
}

pub fn load_configured_hooks(store: &Store, workspace_root: &Path, user_home: Option<&Path>, workspace_trusted: bool) -> nola_engine::HookRunner {
    let (hooks_enabled, plugin_hooks_enabled) = read_hooks_settings(store);
    if !hooks_enabled { return nola_engine::HookRunner::default(); }
    let extra = if plugin_hooks_enabled { enabled_plugin_hook_files_checked(store, workspace_root, workspace_trusted) } else { Vec::new() };
    nola_engine::HookRunner::load_with_options(workspace_root, user_home, workspace_trusted, true, &extra)
}

pub fn enabled_plugin_hook_files(store: &Store, workspace: &Path) -> Vec<PathBuf> {
    enabled_plugin_hook_files_checked(store, workspace, true)
}

fn enabled_plugin_hook_files_checked(store: &Store, workspace: &Path, workspace_trusted: bool) -> Vec<PathBuf> {
    let current_root = workspace.canonicalize().ok();
    let mut out = Vec::new();
    for rec in store.list_module_records::<PluginRecord>(KIND_PLUGIN).unwrap_or_default().into_iter().filter(|r| r.enabled) {
        if rec.id.is_empty() || sanitize_plugin_dir_name(&rec.id) != rec.id {
            continue;
        }
        // Only trust plugins installed into a recorded workspace (never pick up arbitrary
        // `.nola/plugins/<id>/hooks.json` files from an untrusted current workspace).
        let Ok(Some(tools)) = store.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, &rec.id) else {
            continue;
        };
        let Ok(root) = tools.workspace.canonicalize() else { continue; };
        if !workspace_trusted && current_root.as_ref().is_some_and(|cur| path_within_workspace(cur, &root)) {
            continue;
        }
        let cand = root.join(".nola/plugins").join(&rec.id).join("hooks.json");
        let is_safe_regular = fs::symlink_metadata(&cand)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file());
        if is_safe_regular && path_within_workspace(&root, &cand) && !out.contains(&cand) {
            out.push(cand);
        }
    }
    out
}

fn plugin_manifest_id(manifest: &Value, folder_name: &str) -> String { Args(manifest).str_trimmed("id").unwrap_or(folder_name).to_string() }

fn plugin_enabled_state(records: &[PluginRecord], id: &str, folder: &str, manifest: &Value) -> bool {
    records.iter().find(|r| r.id == id || r.id == folder).map(|r| r.enabled)
        .or_else(|| manifest.get("enabled").and_then(Value::as_bool)).unwrap_or(true)
}

pub fn reconcile_enabled_plugins(store: &Store, workspace_root: &Path) -> PluginRuntimeSummary {
    let mut summary = PluginRuntimeSummary::default();
    let records = store.list_module_records::<PluginRecord>(KIND_PLUGIN).unwrap_or_default();
    let stored: BTreeMap<String, &PluginRecord> = records.iter().map(|r| (r.id.clone(), r)).collect();
    for (_discovered_id, folder_name, dir, _nola_opt, _pkg_opt) in collect_all_plugin_dirs(store, workspace_root, &records) {
        let nola_path = dir.join("nola-plugin.json");
        let manifest: Value = if nola_path.is_file() {
            match fs::read_to_string(&nola_path).and_then(|raw| serde_json::from_str(&raw).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))) {
                Ok(v) => v,
                Err(e) => { summary.errors.push(format!("failed to parse {}: {e}", nola_path.display())); continue; }
            }
        } else if let Some(pkg) = read_json_file(&dir.join("package.json")).or_else(|| discover_ecosystem_manifest(&dir, Some(&folder_name))) {
            pkg
        } else { continue };
        let id = plugin_manifest_id(&manifest, &folder_name);
        let safe_id = sanitize_plugin_dir_name(&id);
        let enabled = stored.get(&id).or_else(|| stored.get(&folder_name)).or_else(|| stored.get(&safe_id))
            .map(|r| r.enabled).unwrap_or_else(|| Args(&manifest).bool("enabled", true));
        if !enabled { continue; }
        let m = Args(&manifest);
        summary.enabled_plugins.push(json!({"id": id, "name": m.str_or("name", &id), "version": m.str_or("version", "0.1.0"), "directory": dir.display().to_string()}));
        collect_plugin_tools(&manifest, &id, &dir, &mut summary);
        summary.pages.extend(plugin_page_documents(&dir, &folder_name, &id, &manifest));
        summary.providers.extend(parse_plugin_model_providers(&manifest, &id, &mut summary.errors));
    }
    summary
}

fn read_json_file(path: &Path) -> Option<Value> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() { return None; }
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn is_dsh_cordis_package(pkg: &Value) -> bool {
    pkg.pointer("/exports/./client").is_some() || pkg.pointer("/dsh/client").is_some() || pkg.get("cordis").is_some()
        || ["dependencies", "peerDependencies", "devDependencies"].iter().any(|k| {
            pkg.get(*k).and_then(Value::as_object).is_some_and(|d| d.keys().any(|n| n.starts_with("@deepseek-ai/") || n == "cordis"))
        })
}

fn normalize_render_mode(raw: Option<&str>, has_url: bool) -> &'static str {
    match raw.map(str::trim).unwrap_or("") {
        "html" => "html", "a2ui" => "a2ui", "dsh_cordis" => "dsh_cordis", "local_service" => "local_service",
        _ if has_url => "local_service", _ => "html",
    }
}

fn make_full_page_id(plugin_id: &str, raw_page_id: &str) -> String {
    if raw_page_id.contains(':') { raw_page_id.to_string() } else { format!("{plugin_id}:{raw_page_id}") }
}

fn discover_dir_skills(dir: &Path) -> Vec<String> {
    let mut skills: Vec<String> = fs::read_dir(dir.join("skills")).ok().into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.is_dir() && p.join("SKILL.md").is_file())
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string)).collect();
    skills.sort();
    skills
}

fn build_page_descriptor(
    plugin_id: &str, pkg_name: &str, item: &Value, default_order: i64, default_render_mode: Option<&str>, dsh_cli_available: bool,
) -> Option<Value> {
    let a = Args(item);
    let raw_page_id = a.str_trimmed("id")?;
    let mut title_i18n = item["title_i18n"].as_object().cloned().unwrap_or_default();
    title_i18n.retain(|_, v| v.as_str().is_some_and(|t| !t.trim().is_empty()));
    let url = a.str_or("url", "");
    let render_mode = normalize_render_mode(a.str("render_mode").or(default_render_mode), !url.trim().is_empty());
    let sidebar = item.get("sidebar");
    let default_pinned = sidebar.and_then(|s| s["default_pinned"].as_bool()).unwrap_or(true);
    let order = sidebar.and_then(|s| s["order"].as_i64()).unwrap_or(default_order);
    let permissions = item["permissions"].as_array().map(|vs| vs.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_else(|| vec!["storage.plugin"]);
    Some(json!({
        "id": make_full_page_id(plugin_id, raw_page_id), "page_id": raw_page_id, "plugin_id": plugin_id,
        "package": a.str_trimmed("package").unwrap_or(pkg_name), "title": a.str_trimmed("title").unwrap_or(raw_page_id),
        "title_i18n": title_i18n, "icon": a.str_trimmed("icon").unwrap_or("puzzlepiece.extension"),
        "render_mode": render_mode, "entry": a.str_any(&["entry", "html_path", "file"]).unwrap_or(""), "url": url,
        "sidebar": {"default_pinned": default_pinned, "pinned": default_pinned, "order": order},
        "keep_alive": a.bool("keep_alive", true), "permissions": permissions, "dsh_cli_available": dsh_cli_available
    }))
}

fn has_valid_standalone_ui_page(dir: &Path, desc: &Value) -> bool {
    let (mode, entry, url) = (desc["render_mode"].as_str().unwrap_or("html"), desc["entry"].as_str().unwrap_or("").trim(), desc["url"].as_str().unwrap_or("").trim());
    match mode {
        "local_service" => !url.is_empty() && validate_loopback_http_url(url).is_ok(),
        "html" | "a2ui" | "dsh_cordis" => {
            if mode == "html" && entry.is_empty() && desc["html"].as_str().map(str::trim).is_some_and(|h| !h.is_empty() && h.len() <= MAX_PLUGIN_HTML_BYTES) {
                return true;
            }
            !entry.is_empty() && validate_plugin_entry_rel(dir, entry).ok().map(|rel| dir.join(rel))
                .and_then(|p| fs::symlink_metadata(&p).ok()).is_some_and(|m| !m.file_type().is_symlink() && m.is_file())
        }
        _ => false,
    }
}

fn discover_plugin_pages_in_dir(
    dir: &Path, pkg_name: &str, plugin_id: &str, nola_manifest: Option<&Value>, pkg_manifest: Option<&Value>, dsh_cli_available: bool,
) -> Vec<Value> {
    let p1 = nola_manifest.and_then(|m| m["pages"].as_array()).or_else(|| pkg_manifest.and_then(|p| p.pointer("/nola/pages")).and_then(Value::as_array));
    if let Some(arr) = p1.filter(|a| !a.is_empty()) {
        return arr.iter().filter_map(|it| build_page_descriptor(plugin_id, pkg_name, it, 50, Some("html"), dsh_cli_available))
            .filter(|d| has_valid_standalone_ui_page(dir, d)).collect();
    }
    if let Some(pkg) = pkg_manifest.filter(|p| is_dsh_cordis_package(p)) {
        let client_entry = pkg.pointer("/dsh/client").and_then(Value::as_str)
            .or_else(|| pkg.get("exports").and_then(|e| e.get("./client")).and_then(|c| c.as_str().or_else(|| c.get("import").or_else(|| c.get("default")).and_then(Value::as_str))))
            .unwrap_or("").trim();
        if !client_entry.is_empty() {
            let synthetic = json!({
                "id": "main", "package": pkg["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(pkg_name),
                "title": pkg.pointer("/dsh/displayName").or_else(|| pkg.get("displayName")).or_else(|| pkg.get("name")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(plugin_id),
                "title_i18n": pkg.pointer("/dsh/title_i18n").or_else(|| pkg.get("title_i18n")).filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({})),
                "icon": pkg.pointer("/dsh/icon").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("puzzlepiece.extension"),
                "render_mode": "dsh_cordis", "entry": client_entry, "permissions": ["storage.plugin", "chat.send"]
            });
            return build_page_descriptor(plugin_id, pkg_name, &synthetic, 50, Some("dsh_cordis"), dsh_cli_available)
                .into_iter().filter(|d| has_valid_standalone_ui_page(dir, d)).collect();
        }
    }
    for filename in ["web-pages.json", "pages.json"] {
        if let Some(parsed) = read_json_file(&dir.join(filename)) {
            let arr = json_pages_array(parsed);
            if !arr.is_empty() {
                let default_mode = (filename == "web-pages.json").then_some("local_service");
                return arr.iter().filter_map(|it| build_page_descriptor(plugin_id, pkg_name, it, 60, default_mode, dsh_cli_available))
                    .filter(|d| has_valid_standalone_ui_page(dir, d)).collect();
            }
        }
    }
    Vec::new()
}

fn read_safe_regular_plugin_file(dir: &Path, rel_path: &str) -> Result<String, String> {
    let candidate = dir.join(validate_plugin_entry_rel(dir, rel_path)?);
    let meta = fs::symlink_metadata(&candidate).map_err(|e| format!("plugin file '{rel_path}' unreadable: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() { return Err(format!("plugin file '{rel_path}' must be a regular file")); }
    if meta.len() > MAX_PLUGIN_HTML_BYTES as u64 { return Err(format!("plugin file '{rel_path}' exceeds {MAX_PLUGIN_HTML_BYTES} byte limit")); }
    fs::read_to_string(&candidate).map_err(|e| format!("failed reading plugin file '{rel_path}': {e}"))
}

fn resolve_plugin_dir_for_id(store: &Store, workspace_root: &Path, plugin_id: &str) -> Option<PathBuf> {
    if let Ok(Some(rec)) = store.get_module_record::<PluginRecord>(KIND_PLUGIN, plugin_id) {
        if !rec.entry_path.trim().is_empty() {
            let ep = PathBuf::from(&rec.entry_path);
            if ep.is_dir() { return Some(ep); }
            if let Some(p) = ep.parent().filter(|p| p.is_dir()) { return Some(p.to_path_buf()); }
        }
    }
    let ws_cand = workspace_root.join(".nola/plugins").join(plugin_id);
    if ws_cand.is_dir() { return Some(ws_cand); }
    fs::read_dir(workspace_root.join(".nola/plugins")).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).find(|dir| {
        let folder = dir.file_name().and_then(|s| s.to_str()).unwrap_or("plugin");
        read_json_file(&dir.join("nola-plugin.json")).map_or_else(|| folder.to_string(), |m| plugin_manifest_id(&m, folder)) == plugin_id
    })
}

fn read_manifest_pair(dir: &Path) -> (Option<Value>, Option<Value>) {
    (read_json_file(&dir.join("nola-plugin.json")), read_json_file(&dir.join("package.json")))
}

fn json_pages_array(parsed: Value) -> Vec<Value> {
    match parsed {
        Value::Array(a) => a,
        Value::Object(map) => map.get("pages").and_then(Value::as_array).cloned().unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn validate_loopback_http_url(url_str: &str) -> Result<(), String> {
    let parsed = Url::parse(url_str).map_err(|e| format!("invalid local_service url '{url_str}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || !is_loopback_parsed_url(&parsed) {
        return Err(format!("local_service url '{url_str}' must be a loopback http(s) address"));
    }
    Ok(())
}

fn scan_plugin_root(
    root: &Path,
    require_manifest: bool,
    skip_clone_prefix: bool,
    seen: &mut std::collections::BTreeSet<String>,
    out: &mut Vec<(String, String, PathBuf, Option<Value>, Option<Value>)>,
) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let Some(folder) = dir.file_name().and_then(|s| s.to_str()).map(str::to_string) else { continue };
        if folder.starts_with('.') || (skip_clone_prefix && folder.starts_with("_clone_")) {
            continue;
        }
        let (nola_manifest, pkg_manifest) = read_manifest_pair(&dir);
        if require_manifest && nola_manifest.is_none() && pkg_manifest.is_none() && !dir.join("pages.json").is_file() && !dir.join("web-pages.json").is_file() {
            continue;
        }
        let id = nola_manifest.as_ref().map(|m| plugin_manifest_id(m, &folder)).unwrap_or_else(|| folder.clone());
        if seen.insert(id.clone()) {
            out.push((id, folder, dir, nola_manifest, pkg_manifest));
        }
    }
}

fn collect_all_plugin_dirs(
    store: &Store,
    workspace_root: &Path,
    records: &[PluginRecord],
) -> Vec<(String, String, PathBuf, Option<Value>, Option<Value>)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    scan_plugin_root(&workspace_root.join(".nola/plugins"), true, false, &mut seen, &mut out);

    for rec in records {
        if seen.contains(&rec.id) || rec.entry_path.trim().is_empty() {
            continue;
        }
        let ep = PathBuf::from(&rec.entry_path);
        let dir = if ep.is_dir() { ep } else if let Some(p) = ep.parent() { p.to_path_buf() } else { continue };
        if !dir.is_dir() {
            continue;
        }
        let folder = dir.file_name().and_then(|s| s.to_str()).unwrap_or(&rec.id).to_string();
        let (nola_manifest, pkg_manifest) = read_manifest_pair(&dir);
        if seen.insert(rec.id.clone()) {
            out.push((rec.id.clone(), folder, dir, nola_manifest, pkg_manifest));
        }
    }

    if let Ok(Some(db_path)) = store.database_path() {
        scan_plugin_root(&db_path.with_extension("plugins").join("staged"), false, true, &mut seen, &mut out);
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
    store.get_module_record::<Value>(&kind, &k).map_err(|e| e.to_string())
}

pub fn plugin_storage_set(store: &Store, plugin_id: &str, key: &str, value: Value) -> Result<Value, String> {
    let (kind, k) = validate_plugin_storage_args(plugin_id, key)?;
    store.put_module_record(&kind, &k, &value).map_err(|e| e.to_string())?;
    Ok(value)
}

pub fn plugin_storage_delete(store: &Store, plugin_id: &str, key: &str) -> Result<bool, String> {
    let (kind, k) = validate_plugin_storage_args(plugin_id, key)?;
    store.delete_module_record(&kind, &k).map_err(|e| e.to_string())
}

fn cleanup_plugin_sidebar_prefs(store: &Store, plugin_id: &str) -> Result<(), String> {
    let prefix = format!("{plugin_id}:");
    let Some(mut prefs) = store.get_kv(KV_PLUGIN_SIDEBAR_PREFS).map_err(|e| e.to_string())? else { return Ok(()); };
    if let Some(map) = prefs.as_object_mut() {
        let before = map.len();
        map.retain(|k, _| k != plugin_id && !k.starts_with(&prefix));
        if map.len() != before {
            store.set_kv(KV_PLUGIN_SIDEBAR_PREFS, &prefs).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Update persisted sidebar pin / order preference for a plugin page in KV `plugin_sidebar_prefs`.
pub fn patch_plugin_page_sidebar(
    store: &Store, full_page_id: &str, pinned: Option<bool>, order: Option<i64>,
) -> Result<Value, String> {
    let pid = full_page_id.trim();
    if pid.is_empty() { return Err("full_page_id must not be empty".into()); }
    let mut prefs = store.get_kv(KV_PLUGIN_SIDEBAR_PREFS).map_err(|e| e.to_string())?
        .filter(Value::is_object).unwrap_or_else(|| json!({}));
    let entry = prefs.as_object_mut().expect("object").entry(pid.to_string()).or_insert_with(|| json!({}));
    if !entry.is_object() { *entry = json!({}); }
    if let Some(p) = pinned { entry["pinned"] = json!(p); }
    if let Some(o) = order { entry["order"] = json!(o); }
    let updated = entry.clone();
    store.set_kv(KV_PLUGIN_SIDEBAR_PREFS, &prefs).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "id": pid, "pinned": updated["pinned"].as_bool(), "order": updated["order"].as_i64() }))
}

/// List all enabled interactive plugin pages across Priority 1 (`nola-plugin.json` / `package.json`
/// `nola.pages`), Priority 2 (`dsh_cordis`), and Priority 3 (`web-pages.json` / `pages.json`),
/// merged with KV `plugin_sidebar_prefs` and `dsh_cli_available`.
pub fn list_plugin_pages(store: &Store, workspace_root: &Path) -> Vec<Value> {
    let dsh_cli_available = find_binary_on_path("dsh").is_some();
    let records = store.list_module_records::<PluginRecord>(KIND_PLUGIN).unwrap_or_default();
    let prefs = store.get_kv(KV_PLUGIN_SIDEBAR_PREFS).ok().flatten().unwrap_or_else(|| json!({}));

    let mut pages = Vec::new();
    for (plugin_id, folder, dir, nola_manifest, pkg_manifest) in collect_all_plugin_dirs(store, workspace_root, &records) {
        let enabled_manifest = nola_manifest.as_ref().unwrap_or(&Value::Null);
        if plugin_enabled_state(&records, &plugin_id, &folder, enabled_manifest) {
            pages.extend(discover_plugin_pages_in_dir(
                &dir, &folder, &plugin_id, nola_manifest.as_ref(), pkg_manifest.as_ref(), dsh_cli_available,
            ));
        }
    }

    if let Ok(Some(db_path)) = store.database_path() {
        let global_web_pages = db_path.with_extension("plugins").join("harness/dsh/web-pages.json");
        if let Some(parsed) = read_json_file(&global_web_pages) {
            for item in json_pages_array(parsed) {
                let pid = item.get("plugin_id").or_else(|| item.get("package")).and_then(Value::as_str).unwrap_or("dsh");
                if let Some(desc) = build_page_descriptor(pid, pid, &item, 60, Some("local_service"), dsh_cli_available) {
                    pages.push(desc);
                }
            }
        }
    }

    let mut seen = std::collections::BTreeSet::new();
    pages.retain(|page| seen.insert(page["id"].as_str().unwrap_or_default().to_owned()));
    if let Some(prefs_map) = prefs.as_object() {
        for page in &mut pages {
            let full_id = page["id"].as_str().unwrap_or("").to_string();
            if let Some(override_obj) = prefs_map.get(&full_id).and_then(Value::as_object) {
                if let Some(sidebar) = page.get_mut("sidebar").and_then(Value::as_object_mut) {
                    if let Some(pinned) = override_obj.get("pinned").and_then(Value::as_bool) { sidebar.insert("pinned".into(), json!(pinned)); }
                    if let Some(order) = override_obj.get("order").and_then(Value::as_i64) { sidebar.insert("order".into(), json!(order)); }
                }
            }
        }
    }

    pages.sort_by(|a, b| {
        let oa = a["sidebar"]["order"].as_i64().unwrap_or(50);
        let ob = b["sidebar"]["order"].as_i64().unwrap_or(50);
        let pinned = |p: &Value| p["sidebar"]["pinned"] == true;
        oa.cmp(&ob).then_with(|| pinned(b).cmp(&pinned(a))).then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    pages
}

/// Read an interactive plugin page document (safe regular HTML/A2UI entry file, or
/// `dsh_cordis` / loopback-validated `local_service` launch descriptor).
pub fn read_plugin_page_document(store: &Store, workspace_root: &Path, full_page_id: &str) -> Result<Value, String> {
    let target = full_page_id.trim();
    if target.is_empty() {
        return Err("page id must not be empty".into());
    }
    let mut page = list_plugin_pages(store, workspace_root)
        .into_iter()
        .find(|p| p["id"].as_str() == Some(target) || p["page_id"].as_str() == Some(target))
        .ok_or_else(|| format!("plugin_page_not_found: {target}"))?;

    let plugin_id = page["plugin_id"].as_str().unwrap_or("").to_string();
    let render_mode = page["render_mode"].as_str().unwrap_or("html").to_string();
    let entry = page["entry"].as_str().unwrap_or("").to_string();
    let url_str = page["url"].as_str().unwrap_or("").to_string();

    match render_mode.as_str() {
        "html" => {
            let dir = resolve_plugin_dir_for_id(store, workspace_root, &plugin_id)
                .ok_or_else(|| format!("plugin directory not found for '{plugin_id}'"))?;
            let (nola_manifest, pkg_manifest) = read_manifest_pair(&dir);
            let page_id_short = page["page_id"].as_str().unwrap_or("");
            let inline_html = nola_manifest
                .as_ref()
                .and_then(|m| m["pages"].as_array())
                .or_else(|| pkg_manifest.as_ref().and_then(|p| p.pointer("/nola/pages")).and_then(Value::as_array))
                .and_then(|arr| arr.iter().find(|it| it["id"].as_str() == Some(page_id_short) || it["id"].as_str() == Some(target)))
                .and_then(|it| it["html"].as_str())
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
            page["a2ui"] = if !entry.is_empty() {
                let raw = read_safe_regular_plugin_file(&dir, &entry)?;
                serde_json::from_str::<Value>(&raw).map_err(|e| format!("invalid a2ui document '{entry}': {e}"))?
            } else {
                json!({})
            };
            page["html"] = json!("");
        }
        "dsh_cordis" => {
            let dsh_cli_available = find_binary_on_path("dsh").is_some();
            page["dsh_cli_available"] = json!(dsh_cli_available);
            page["native_compat"] = json!(true);
            page["launch"] = json!({
                "runtime": "dsh", "profile": "web",
                "plugin": page["package"].as_str().unwrap_or(&plugin_id),
                "client_entry": entry, "install_package": "@deepseek-ai/dsh", "ready": true
            });
            let title_text = page["title"].as_str().unwrap_or(&plugin_id);
            let pkg_text = page["package"].as_str().unwrap_or(&plugin_id);
            let entry_rel = entry.trim().trim_start_matches("./");
            let plugin_dir = resolve_plugin_dir_for_id(store, workspace_root, &plugin_id);
            let pkg_desc = plugin_dir
                .as_ref()
                .and_then(|dir| read_json_file(&dir.join("package.json")))
                .and_then(|pkg| pkg.get("description").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default();
            let client_source = if !entry_rel.is_empty() {
                plugin_dir
                    .as_ref()
                    .and_then(|dir| read_safe_regular_plugin_file(dir, entry_rel).ok())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let title_json = serde_json::to_string(title_text)
                .unwrap_or_else(|_| "\"Plugin\"".into())
                .replace("</", "<\\/");
            let pkg_json = serde_json::to_string(pkg_text)
                .unwrap_or_else(|_| "\"\"".into())
                .replace("</", "<\\/");
            let desc_json = serde_json::to_string(&pkg_desc)
                .unwrap_or_else(|_| "\"\"".into())
                .replace("</", "<\\/");
            let safe_script = {
                let mut out = String::with_capacity(client_source.len());
                let bytes = client_source.as_bytes();
                let mut i = 0;
                while i < bytes.len() {
                    if i + 8 <= bytes.len() && bytes[i..i + 8].eq_ignore_ascii_case(b"</script") {
                        out.push_str("<\\/");
                        out.push_str(&client_source[i + 2..i + 8]);
                        i += 8;
                    } else if let Some(ch) = client_source[i..].chars().next() {
                        out.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                out
            };
            let inline_module = if safe_script.trim().is_empty() {
                String::new()
            } else if safe_script.contains("export default ") {
                let body = safe_script.replacen("export default ", "const __nolaDshDefault = ", 1);
                format!(
                    "<script type=\"module\">\n{body}\nwindow.__nolaDshModule = {{ default: typeof __nolaDshDefault === 'function' ? __nolaDshDefault : undefined }};\n</script>"
                )
            } else {
                let body = safe_script
                    .replace("export async function ", "async function ")
                    .replace("export function ", "function ")
                    .replace("export const ", "const ");
                format!(
                    "<script type=\"module\">\n{body}\nwindow.__nolaDshModule = {{ mount: typeof mount === 'function' ? mount : undefined, render: typeof render === 'function' ? render : undefined }};\n</script>"
                )
            };
            page["html"] = json!(format!(
                r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<style>
  :root {{ color-scheme: light dark; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }}
  body {{ margin: 0; padding: 24px; background: var(--nola-canvas, transparent); color: var(--nola-content, inherit); }}
  .dsh-card {{ max-width: 720px; border: 1px solid var(--nola-border, rgba(127,127,127,.22)); border-radius: 14px; padding: 18px 20px; background: var(--nola-surface, rgba(127,127,127,.06)); }}
  .dsh-card h1 {{ margin: 0 0 6px; font-size: 18px; font-weight: 650; }}
  .dsh-meta {{ margin: 0 0 12px; font-size: 12px; color: var(--nola-muted, inherit); opacity: .82; }}
  .dsh-output {{ font-size: 14px; line-height: 1.6; white-space: pre-wrap; }}
</style>
</head>
<body>
<div id="dsh-root"></div>
<script type="module">
  const pluginTitle = {title_json};
  const pluginPkg = {pkg_json};
  window.dsh = window.dsh || {{
    plugin: pluginPkg,
    title: pluginTitle,
    postToHost: (type, payload) => window.parent?.postMessage({{ source: 'nola-plugin', type, payload }}, '*'),
  }};
</script>
{inline_module}
<script type="module">
  const root = document.getElementById('dsh-root');
  const pluginTitle = {title_json};
  const pluginPkg = {pkg_json};
  const pluginDesc = {desc_json};
  function renderCard(bodyText) {{
    const card = document.createElement('div');
    card.className = 'dsh-card';
    const h1 = document.createElement('h1'); h1.textContent = pluginTitle;
    const meta = document.createElement('p'); meta.className = 'dsh-meta'; meta.textContent = pluginPkg + ' · Nola Native DSH Runtime';
    card.append(h1, meta);
    const text = bodyText || pluginDesc;
    if (text) {{
      const out = document.createElement('div'); out.className = 'dsh-output'; out.textContent = text;
      card.append(out);
    }}
    root.replaceChildren(card);
  }}
  async function boot() {{
    const mod = window.__nolaDshModule || {{}};
    const fn = typeof mod.default === 'function' ? mod.default : typeof mod.mount === 'function' ? mod.mount : typeof mod.render === 'function' ? mod.render : null;
    if (fn) {{
      try {{
        const result = await fn(root, {{ plugin: pluginPkg, title: pluginTitle, host: window.dsh }});
        if (typeof result === 'string' && !root.innerHTML.trim()) {{
          renderCard(result);
        }}
        if (root.childNodes.length > 0) return;
      }} catch (err) {{
        renderCard(String(err?.message || err));
        return;
      }}
    }}
    renderCard('');
  }}
  void boot();
</script>
</body>
</html>"#
            ));
        }
        "local_service" => {
            validate_loopback_http_url(&url_str)?;
            page["launch"] = json!({ "runtime": "local_service", "url": url_str, "ready": true });
            page["html"] = json!("");
        }
        other => return Err(format!("unsupported plugin render_mode '{other}'")),
    }
    Ok(page)
}

pub fn read_plugin_page_asset(
    store: &Store, workspace_root: &Path, plugin_id: &str, page_slug: &str, asset_rel: &str,
) -> Result<(Vec<u8>, &'static str), (u16, String)> {
    const MAX_PLUGIN_ASSET_BYTES: u64 = 8 * 1024 * 1024;
    let (pid, slug, rel_raw) = (plugin_id.trim(), page_slug.trim(), asset_rel.trim());
    if pid.is_empty() || slug.is_empty() || rel_raw.is_empty() { return Err((400, "plugin_id, page_slug, and asset path are required".into())); }
    if rel_raw.contains(['\0', '\\']) { return Err((400, "invalid plugin asset path".into())); }
    let full_page_id = format!("{pid}:{slug}");
    if !list_plugin_pages(store, workspace_root).iter().any(|p| p["id"].as_str() == Some(full_page_id.as_str())) {
        return Err((404, format!("plugin_page_not_found: {full_page_id}")));
    }
    if matches!(rel_raw.trim_start_matches("./").to_ascii_lowercase().as_str(), "nola-plugin.json" | "package.json" | "hooks.json" | ".env") {
        return Err((403, "plugin manifest/config files cannot be served as page assets".into()));
    }
    let dir = resolve_plugin_dir_for_id(store, workspace_root, pid).ok_or_else(|| (404, format!("plugin_not_found: {pid}")))?;
    let canon_root = fs::canonicalize(&dir).map_err(|e| (404, format!("plugin directory unavailable for '{pid}': {e}")))?;
    let candidate = canon_root.join(validate_plugin_entry_rel(&canon_root, rel_raw).map_err(|e| (400, e))?);
    let meta = fs::symlink_metadata(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { (404, format!("plugin asset '{rel_raw}' not found")) }
        else { (400, format!("plugin asset '{rel_raw}' unreadable: {e}")) }
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() { return Err((400, format!("plugin asset '{rel_raw}' must be a regular file"))); }
    let canon_file = fs::canonicalize(&candidate).map_err(|e| (400, format!("failed to canonicalize plugin asset: {e}")))?;
    if !canon_file.starts_with(&canon_root) { return Err((403, format!("plugin asset '{rel_raw}' escapes plugin root directory"))); }
    if meta.len() > MAX_PLUGIN_ASSET_BYTES { return Err((413, format!("plugin asset '{rel_raw}' exceeds {MAX_PLUGIN_ASSET_BYTES} byte limit"))); }
    let bytes = fs::read(&canon_file).map_err(|e| (500, format!("failed reading plugin asset '{rel_raw}': {e}")))?;
    let content_type = match canon_file.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref().unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8", "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8", "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif",
        "webp" => "image/webp", "ico" => "image/x-icon", "woff2" => "font/woff2", "woff" => "font/woff",
        _ => "application/octet-stream",
    };
    Ok((bytes, content_type))
}

/// Smoke-test an installed plugin: verify record, staged directory/manifest,
/// safe regular HTML/A2UI entry files, loopback `local_service` URLs, and `dsh` CLI availability.
pub fn test_plugin(store: &Store, workspace_root: &Path, id: &str) -> Value {
    let target_id = id.trim();
    let dsh_cli_available = find_binary_on_path("dsh").is_some();
    let (mut warnings, mut errors, mut render_modes) = (Vec::<String>::new(), Vec::new(), Vec::new());
    let record = store.get_module_record::<PluginRecord>(KIND_PLUGIN, target_id).ok().flatten();
    let dir = resolve_plugin_dir_for_id(store, workspace_root, target_id);

    if record.is_none() && dir.is_none() {
        errors.push(format!("plugin not found: {target_id}"));
        return json!({
            "ok": false, "plugin_id": target_id, "runtime": "unknown", "render_modes": [],
            "pages": [], "dsh_cli_available": dsh_cli_available, "warnings": warnings, "errors": errors
        });
    }

    let runtime = record
        .as_ref()
        .and_then(|r| r.capabilities.iter().find_map(|c| c.strip_prefix("runtime:")))
        .unwrap_or("nola")
        .to_string();

    let mut parse_json = |path: PathBuf, label: &str| -> Option<Value> {
        if !path.exists() { return None; }
        match fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string())) {
            Ok(v) => Some(v),
            Err(e) => { errors.push(format!("invalid {label}: {e}")); None }
        }
    };

    let mut pages = Vec::new();
    let mut providers = Vec::new();
    if let Some(ref plugin_dir) = dir {
        let nola_manifest = parse_json(plugin_dir.join("nola-plugin.json"), "nola-plugin.json");
        let pkg_manifest = parse_json(plugin_dir.join("package.json"), "package.json");
        if nola_manifest.is_none() && pkg_manifest.is_none() && errors.is_empty() {
            errors.push("plugin directory missing nola-plugin.json or package.json".into());
        }
        if let Some(ref nm) = nola_manifest {
            providers = parse_plugin_model_providers(nm, target_id, &mut errors);
        }
        let folder = plugin_dir.file_name().and_then(|s| s.to_str()).unwrap_or(target_id);
        pages = discover_plugin_pages_in_dir(
            plugin_dir, folder, target_id, nola_manifest.as_ref(), pkg_manifest.as_ref(), dsh_cli_available,
        );
        for p in &pages {
            let mode = p["render_mode"].as_str().unwrap_or("html").to_string();
            if !render_modes.contains(&mode) { render_modes.push(mode.clone()); }
            let (pid, entry, url_str) = (p["id"].as_str().unwrap_or(""), p["entry"].as_str().unwrap_or(""), p["url"].as_str().unwrap_or(""));
            match mode.as_str() {
                "html" if !entry.is_empty() => {
                    if let Err(e) = read_safe_regular_plugin_file(plugin_dir, entry) {
                        errors.push(format!("page '{pid}': {e}"));
                    }
                }
                "a2ui" if !entry.is_empty() => match read_safe_regular_plugin_file(plugin_dir, entry) {
                    Ok(raw) => if let Err(e) = serde_json::from_str::<Value>(&raw) { errors.push(format!("page '{pid}': invalid a2ui JSON: {e}")); }
                    Err(e) => errors.push(format!("page '{pid}': {e}")),
                },
                "local_service" => {
                    if validate_loopback_http_url(url_str).is_err() {
                        errors.push(format!("page '{pid}': local_service URL '{url_str}' must be loopback http(s)"));
                    }
                }
                _ => {}
            }
        }
    } else if record.is_some() {
        warnings.push("plugin is registered without a local staged directory".into());
    }

    let discovered_skills = dir.as_deref().map(discover_dir_skills).unwrap_or_default();

    json!({
        "ok": errors.is_empty(), "plugin_id": target_id, "runtime": runtime, "native_compat": true,
        "render_modes": render_modes, "pages": pages, "providers": providers,
        "skills": discovered_skills, "warnings": warnings, "errors": errors
    })
}

pub fn count_plugin_hooks_in_dir(dir: &Path) -> usize {
    let path = dir.join("hooks.json");
    let Some(val) = read_json_file(&path) else { return 0; };
    if let Some(arr) = val.as_array() {
        arr.len()
    } else if let Some(arr) = val.get("hooks").and_then(Value::as_array) {
        arr.len()
    } else if let Some(obj) = val.as_object() {
        obj.values()
            .map(|v| v.as_array().map(Vec::len).unwrap_or(usize::from(!v.is_null())))
            .sum()
    } else {
        0
    }
}

pub fn list_harness_plugins(store: Option<&Store>, workspace_root: &Path) -> Value {
    let (pi_available, dsh_available) = (find_binary_on_path("pi").is_some(), find_binary_on_path("dsh").is_some());
    let (hooks_enabled, plugin_hooks_enabled) = store.map(read_hooks_settings).unwrap_or((false, false));
    let records = store.and_then(|s| s.list_module_records::<PluginRecord>(KIND_PLUGIN).ok()).unwrap_or_default();
    let (mut discovered_plugins, mut nola_packages, mut pi_packages, mut dsh_packages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());

    let plugin_dirs = match store {
        Some(s) => collect_all_plugin_dirs(s, workspace_root, &records),
        None => {
            let mut seen = std::collections::BTreeSet::new();
            let mut out = Vec::new();
            scan_plugin_root(&workspace_root.join(".nola/plugins"), true, false, &mut seen, &mut out);
            out
        }
    };
    for (discovered_id, folder_name, dir, nola_manifest, pkg_manifest) in plugin_dirs {
        let Some(primary) = nola_manifest.as_ref().or(pkg_manifest.as_ref()) else { continue };
        let id = nola_manifest.as_ref().map(|m| plugin_manifest_id(m, &folder_name)).unwrap_or(discovered_id);
        let m = Args(primary);
        let name = nola_manifest.as_ref().and_then(|n| n["name"].as_str())
            .or_else(|| pkg_manifest.as_ref().and_then(|p| p.pointer("/dsh/displayName").or_else(|| p.get("name")).and_then(Value::as_str)))
            .filter(|s| !s.trim().is_empty()).unwrap_or(&id).to_string();
        let version = m.str_or("version", "0.1.0").to_string();
        let stored = records.iter().find(|r| r.id == id);
        let scope = |prefix: &str| stored.and_then(|r| r.capabilities.iter().find_map(|cap| cap.strip_prefix(prefix)));
        let inferred_runtime = if nola_manifest.is_none() && pkg_manifest.as_ref().is_some_and(is_dsh_cordis_package) {
            "dsh"
        } else if nola_manifest.is_none() && pkg_manifest.as_ref().is_some_and(|p| p.get("pi").is_some()) {
            "pi"
        } else {
            "nola"
        };
        let runtime = scope("runtime:").or_else(|| m.str("runtime")).unwrap_or(inferred_runtime);
        let source = scope("source:").or_else(|| m.str("source")).map(str::to_string).unwrap_or_else(|| format!("{name}@{version}"));
        let pages: Vec<Value> = discover_plugin_pages_in_dir(&dir, &folder_name, &id, nola_manifest.as_ref(), pkg_manifest.as_ref(), dsh_available)
            .into_iter().map(|p| json!({"id": p["id"], "title": p["title"], "render_mode": p["render_mode"]})).collect();
        let links: Vec<Value> = primary["links"].as_array().map(|arr| {
            arr.iter().filter_map(|l| l["url"].as_str().map(|url| json!({"title": l["title"].as_str().unwrap_or(url), "url": url}))).collect()
        }).unwrap_or_default();
        let enabled = plugin_enabled_state(&records, &id, &folder_name, primary);
        let tools_rec = store.and_then(|s| s.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, &id).ok().flatten());
        let mcp_count = tools_rec.as_ref().map(|t| t.servers.len()).unwrap_or(0);
        let has_mcp = mcp_count > 0;
        let bundle_rec = store.and_then(|s| bundle::Bundle::load(s, &id).ok());
        let needs_configuration = bundle_rec.as_ref().is_some_and(|b| !b.configured && !b.settings.is_empty());
        let mcp_paused_for_config = enabled && needs_configuration && has_mcp;
        let providers_count = bundle_rec.as_ref().map(|b| b.providers.len()).unwrap_or(0);
        let skills_count = discover_dir_skills(&dir).len();
        let hooks_count = count_plugin_hooks_in_dir(&dir);
        let hooks_active = enabled && hooks_count > 0 && hooks_enabled && plugin_hooks_enabled;
        let pages_count = pages.len();
        let configurable = has_mcp
            || bundle_rec.as_ref().is_some_and(|b| !b.settings.is_empty() || !b.providers.is_empty() || !b.sources.is_empty());
        let pkg_entry = json!({
            "id": id, "name": name, "version": version, "configurable": configurable, "enabled": enabled,
            "needs_configuration": needs_configuration,
            "mcp_paused_for_config": mcp_paused_for_config,
            "skills_count": skills_count,
            "mcp_count": mcp_count,
            "providers_count": providers_count,
            "pages_count": pages_count,
            "hooks_count": hooks_count,
            "hooks_active": hooks_active,
            "source": source, "pages": if enabled { pages } else { Vec::new() }, "links": if enabled { links } else { Vec::new() }
        });
        match runtime {
            "pi" => pi_packages.push(pkg_entry),
            "dsh" => dsh_packages.push(pkg_entry),
            _ => nola_packages.push(pkg_entry),
        }
        discovered_plugins.push(json!({
            "id": id, "name": name, "version": version, "runtime": runtime,
            "entry_path": stored.map(|s| s.entry_path.as_str()).unwrap_or_else(|| m.str_or("entry_path", "")),
            "manifest_path": dir.join(if nola_manifest.is_some() { "nola-plugin.json" } else { "package.json" }).display().to_string(),
            "enabled": enabled,
            "needs_configuration": needs_configuration,
            "mcp_paused_for_config": mcp_paused_for_config,
            "skills_count": skills_count,
            "mcp_count": mcp_count,
            "providers_count": providers_count,
            "pages_count": pages_count,
            "hooks_count": hooks_count,
            "hooks_active": hooks_active,
            "capabilities": stored.map(|s| json!(s.capabilities)).unwrap_or_else(|| primary.get("capabilities").cloned().unwrap_or_else(|| json!([]))),
            "native_compat": true, "source": "manifest"
        }));
    }
    for rec in records {
        if discovered_plugins.iter().any(|p| p["id"] == rec.id) { continue; }
        let src = if rec.id.starts_with("harness:") { rec.name.clone() } else { format!("{}@{}", rec.name, rec.version) };
        let tools_rec = store.and_then(|s| s.get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, &rec.id).ok().flatten());
        let mcp_count = tools_rec.as_ref().map(|t| t.servers.len()).unwrap_or(0);
        let has_mcp = mcp_count > 0;
        let bundle_rec = store.and_then(|s| bundle::Bundle::load(s, &rec.id).ok());
        let needs_configuration = bundle_rec.as_ref().is_some_and(|b| !b.configured && !b.settings.is_empty());
        let mcp_paused_for_config = rec.enabled && needs_configuration && has_mcp;
        let providers_count = bundle_rec.as_ref().map(|b| b.providers.len()).unwrap_or(0);
        let configurable = has_mcp
            || bundle_rec.as_ref().is_some_and(|b| !b.settings.is_empty() || !b.providers.is_empty() || !b.sources.is_empty());
        let runtime = rec.capabilities.iter().find_map(|c| c.strip_prefix("runtime:")).unwrap_or_else(|| {
            if rec.capabilities.iter().any(|c| c.trim().eq_ignore_ascii_case("pi")) { "pi" }
            else if rec.capabilities.iter().any(|c| c.trim().eq_ignore_ascii_case("dsh")) { "dsh" }
            else { "nola" }
        });
        let pkg_entry = json!({
            "id": rec.id, "name": rec.name, "version": rec.version, "configurable": configurable, "enabled": rec.enabled,
            "needs_configuration": needs_configuration,
            "mcp_paused_for_config": mcp_paused_for_config,
            "skills_count": 0,
            "mcp_count": mcp_count,
            "providers_count": providers_count,
            "pages_count": 0,
            "hooks_count": 0,
            "hooks_active": false,
            "source": src, "pages": [], "links": []
        });
        match runtime {
            "pi" => pi_packages.push(pkg_entry),
            "dsh" => dsh_packages.push(pkg_entry),
            _ => nola_packages.push(pkg_entry),
        }
        discovered_plugins.push(json!({
            "id": rec.id, "name": rec.name, "version": rec.version, "runtime": runtime, "entry_path": rec.entry_path,
            "enabled": rec.enabled,
            "needs_configuration": needs_configuration,
            "mcp_paused_for_config": mcp_paused_for_config,
            "skills_count": 0,
            "mcp_count": mcp_count,
            "providers_count": providers_count,
            "pages_count": 0,
            "hooks_count": 0,
            "hooks_active": false,
            "capabilities": rec.capabilities, "native_compat": true, "source": "store"
        }));
    }
    json!({
        "profiles": [
            {"runtime": "nola", "profile": "native", "available": true, "native_compat": true, "cli_available": true, "packages": nola_packages},
            {"runtime": "dsh", "profile": "web", "available": true, "native_compat": true, "cli_available": dsh_available, "packages": dsh_packages},
            {"runtime": "pi", "profile": "pi", "available": true, "native_compat": true, "cli_available": pi_available, "packages": pi_packages}
        ],
        "plugins": discovered_plugins
    })
}

fn plugin_root_dir_from_entry(entry_path: &str, plugin_id: &str) -> Option<PathBuf> {
    let ep = Path::new(entry_path);
    let mut cur = if ep.is_dir() { Some(ep) } else { ep.parent() };
    let fallback = cur.map(Path::to_path_buf);
    while let Some(dir) = cur {
        if dir.join("nola-plugin.json").is_file() || dir.join("package.json").is_file() || dir.join("pages.json").is_file() {
            return Some(dir.to_path_buf());
        }
        if dir.file_name().and_then(|s| s.to_str()) == Some(plugin_id)
            && dir.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()) == Some("plugins")
        {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    fallback
}

pub fn active_desktop_plugin_pages(workspace_root: &Path, records: &[PluginRecord]) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut seen_ids = std::collections::BTreeSet::new();
    if let Ok(entries) = fs::read_dir(workspace_root.join(".nola/plugins")) {
        for entry in entries.flatten() {
            let (dir, folder) = (entry.path(), entry.file_name());
            let Some(package) = folder.to_str().filter(|p| !p.starts_with('.')) else { continue };
            if !dir.is_dir() { continue; }
            let manifest = read_json_file(&dir.join("nola-plugin.json")).unwrap_or(Value::Null);
            let id = plugin_manifest_id(&manifest, package);
            seen_ids.insert(id.clone());
            if plugin_enabled_state(records, &id, package, &manifest) {
                pages.extend(plugin_page_documents(&dir, package, &id, &manifest));
            }
        }
    }
    for rec in records {
        if !rec.enabled || seen_ids.contains(&rec.id) || rec.entry_path.trim().is_empty() { continue; }
        let Some(dir) = plugin_root_dir_from_entry(&rec.entry_path, &rec.id).filter(|d| d.is_dir()) else { continue };
        let package = dir.file_name().and_then(|s| s.to_str()).unwrap_or(&rec.id);
        let manifest = read_json_file(&dir.join("nola-plugin.json")).unwrap_or(Value::Null);
        seen_ids.insert(rec.id.clone());
        pages.extend(plugin_page_documents(&dir, package, &rec.id, &manifest));
    }
    pages.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    pages
}

fn plugin_page_documents(dir: &Path, pkg_name: &str, plugin_id: &str, manifest: &Value) -> Vec<Value> {
    read_json_file(&dir.join("pages.json")).map(json_pages_array)
        .unwrap_or_else(|| manifest["pages"].as_array().cloned().unwrap_or_default())
        .into_iter().filter_map(|item| {
            let id = item["id"].as_str().filter(|s| !s.trim().is_empty())?;
            let title = item["title"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(id);
            let html = item["html"].as_str().map(str::to_string)
                .or_else(|| Args(&item).str_any(&["entry", "html_path", "file"]).map(|rel| read_safe_regular_plugin_file(dir, rel).unwrap_or_default()))
                .unwrap_or_default();
            Some(json!({"id": id, "title": title, "package": item["package"].as_str().unwrap_or(pkg_name), "plugin_id": plugin_id, "html": html}))
        }).collect()
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(LocalModelManageTool { suite: Arc::clone(suite) }));
    registry.register(Arc::new(PluginManageTool { suite: Arc::clone(suite) }));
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
                upsert_record_res(&self.suite, KIND_LOCAL_MODEL, &rec.id, &rec, format!("Registered local model '{}'", rec.name), "local_model_error")
            }
            "list" => list_records_res::<LocalModelRecord>(&self.suite, KIND_LOCAL_MODEL, "models", "local model", "local_model_error"),
            "hardware" => ok_json(probe_hardware(), "Probed host hardware"),
            "engine_status" => {
                let st = probe_engine_status(a.str_or("engine", "llama.cpp"));
                let msg = Args(&st).str_or("message", "Engine probed").to_string();
                ok_json(st, msg)
            }
            "setup" => {
                let res = run_engine_setup_with_opt_in_and_variant(a.str_or("engine", "llama.cpp"), a.bool("opt_in_install", false), a.str("variant"));
                let msg = Args(&res).str_or("message", "Engine setup evaluated").to_string();
                ok_json(res, msg)
            }
            "recommend" => ok_json(recommend_local_models(&probe_hardware()), "Computed local model recommendations"),
            "search_hub" => {
                if !ctx.network_allowed {
                    return err_tool("network_disabled", "Hub model search is disabled because network access is off for this run.");
                }
                let (query, engine) = (a.str_or("query", ""), a.str_or("engine", "llama.cpp"));
                match search_hub_models(query, engine, a.str("mirror_base")) {
                    Ok(models) => ok_json(json!({"query": query, "engine": engine, "count": models.len(), "models": models}), format!("Found {} hub model candidate(s)", models.len())),
                    Err(e) => err_tool("hub_search_error", e),
                }
            }
            "start" => {
                let id_arg = a.str_or("id", "");
                let stored = (!id_arg.is_empty()).then(|| self.suite.get_record::<LocalModelRecord>(KIND_LOCAL_MODEL, id_arg).ok().flatten()).flatten();
                let engine = a.str("engine").map(str::to_string).or_else(|| stored.as_ref().map(|r| r.engine.clone())).unwrap_or_else(|| "llama.cpp".into());
                let model_path = a.str_any(&["model_path", "path"]).map(str::to_string)
                    .or_else(|| stored.as_ref().and_then(|r| r.path.clone()))
                    .or_else(|| stored.as_ref().map(|r| r.name.clone()))
                    .unwrap_or_default();
                let port = a.u64("port").and_then(|p| u16::try_from(p).ok()).unwrap_or(8081);
                match LocalModelProcessManager::global().start_local_model(id_arg, &engine, &model_path, port, &a.str_list("extra_args")) {
                    Ok(started) => ok_json(started, format!("Started local model server ({engine}) on port {port}")),
                    Err(e) => err_tool("start_failed", e),
                }
            }
            "stop" => match a.req_str("id") {
                Err(e) => e,
                Ok(id) => match LocalModelProcessManager::global().stop_local_model(id) {
                    Ok(res) => ok_json(res, format!("Stop requested for local model '{id}'")),
                    Err(e) => err_tool("stop_failed", e),
                },
            },
            "download_start" => {
                if !ctx.network_allowed { return err_tool("network_denied", "model download blocked by network policy"); }
                let (Ok(url), Ok(dest_path)) = (a.req_str("url"), a.req_str_any(&["dest_path", "path"], "dest_path")) else {
                    return a.req_str("url").and_then(|_| a.req_str_any(&["dest_path", "path"], "dest_path")).unwrap_err();
                };
                let plan = ModelDownloadPlan {
                    id: a.str("download_id").map(str::to_string),
                    name: a.str_or("name", "local-model").to_string(),
                    engine: a.str_or("engine", "llama.cpp").to_string(),
                    url: url.to_string(), dest_path: dest_path.to_string(),
                    sha256: a.str("sha256").map(str::to_string),
                    quantization: a.str("quantization").map(str::to_string),
                    expected_bytes: a.u64("expected_bytes"),
                };
                match ModelDownloadManager::global().start_download(&self.suite.store, plan) {
                    Ok(st) => ok_val(&st, format!("Started model download '{}'", st.download_id)),
                    Err(e) => err_tool("download_error", e),
                }
            }
            "download_status" => ok_json(ModelDownloadManager::global().current_status(&self.suite.store), "Fetched model download status"),
            "download_cancel" => match a.req_str_any(&["download_id", "id"], "download_id") {
                Err(e) => e,
                Ok(dl_id) => match ModelDownloadManager::global().cancel_download(&self.suite.store, Some(dl_id)) {
                    Ok(res) => ok_json(res, format!("Cancelled model download '{dl_id}'")),
                    Err(e) => err_tool("download_error", e),
                },
            },
            "running" => {
                let running = LocalModelProcessManager::global().list_running_models();
                ok_json(json!({"count": running.len(), "running": running}), format!("{} local model server(s) running", running.len()))
            }
            "probe" => {
                let endpoint = a.str_or("endpoint", "http://127.0.0.1:8081");
                let raw_url = format!("{}/v1/models", endpoint.trim_end_matches('/'));
                let parsed = match Url::parse(&raw_url) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => u,
                    _ => return err_tool("invalid_endpoint", "endpoint must be a valid http(s) URL"),
                };
                let mut builder = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(5))
                    .redirect(reqwest::redirect::Policy::none());
                if !is_loopback_parsed_url(&parsed) {
                    if !ctx.network_allowed { return err_tool("network_denied", "non-loopback endpoint probe blocked by network policy"); }
                    let (_validated, host, addrs) = match nola_tools::web::resolve_and_validate_public_url(&raw_url) {
                        Ok(v) => v,
                        Err(e) => return err_tool("ssrf_blocked", e),
                    };
                    builder = builder.resolve_to_addrs(&host, &addrs);
                }
                let res = builder.build().and_then(|c| c.get(parsed).send());
                match res {
                    Ok(resp) if resp.status().is_success() => {
                        let mut buf = Vec::new();
                        let _ = resp.take(MAX_PROBE_BODY_BYTES).read_to_end(&mut buf);
                        let body: Value = serde_json::from_slice(&buf).unwrap_or(json!({}));
                        ok_json(json!({"endpoint": endpoint, "reachable": true, "models": body}), format!("Probed local endpoint {endpoint}"))
                    }
                    Ok(resp) => err_tool("probe_failed", format!("{raw_url} returned HTTP {}", resp.status())),
                    Err(e) => err_tool("probe_error", e.to_string()),
                }
            }
            "delete" => match a.req_str("id") {
                Err(e) => e,
                Ok(id) => delete_record_res(&self.suite, KIND_LOCAL_MODEL, id, "local model", "local_model_error"),
            },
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
            "Install, test, reconcile, list, inspect interactive pages/catalog, register, or remove plugins. Nola natively executes compatible plugins (including DeepSeek Harness and Pi plugins) without requiring external `dsh` or `pi` CLIs: plugin skills are loaded directly via `skill_load`, plugin scripts run directly with node/python via `bash`, and standalone UI pages render natively in Nola. When the user gives a plugin URL, GitHub repository URL, npm package, or local plugin directory in natural language, call action='install' with source=<url|pkg|path>, then call action='test' with id=<plugin_id> to verify the plugin, its skills, and any standalone UI pages.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["register", "install", "test", "reconcile", "list", "catalog", "pages", "providers", "delete"] },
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

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        match a.action() {
            "register" => {
                let entry_path = a.str_or("entry_path", "").trim().to_string();
                if !entry_path.is_empty() {
                    let p = Path::new(&entry_path);
                    let resolved = if p.is_absolute() { p.to_path_buf() } else { self.suite.workspace_root.join(p) };
                    if !nola_tools::path_within_workspace(&self.suite.workspace_root, &resolved)
                        || crate::data_sources::is_sensitive_local_path(&resolved)
                    {
                        return err_tool("workspace_boundary_denied", format!("plugin entry_path escapes workspace or targets a sensitive path: {entry_path}"));
                    }
                }
                let raw_id = a.str("id").map(str::trim).filter(|s| !s.is_empty());
                let plugin_id = match raw_id {
                    Some(id) => {
                        if sanitize_plugin_dir_name(id) != id {
                            return err_tool("invalid_plugin_id", format!("invalid plugin id '{id}': must be a safe identifier without path separators"));
                        }
                        id.to_string()
                    }
                    None => new_id(),
                };
                let rec = PluginRecord {
                    id: plugin_id,
                    name: a.str_or("name", "plugin").to_string(),
                    version: a.str_or("version", "0.1.0").to_string(),
                    entry_path,
                    enabled: true, capabilities: Vec::new(),
                };
                upsert_record_res(&self.suite, KIND_PLUGIN, &rec.id, &rec, format!("Registered plugin '{}'", rec.name), "plugin_error")
            }
            "install" => match a.req_str("source") {
                Err(e) => e,
                Ok(source) => {
                    let src = source.trim();
                    let local_candidate = {
                        let p = Path::new(src);
                        if p.is_absolute() { p.to_path_buf() } else { self.suite.workspace_root.join(p) }
                    };
                    let is_remote = src.starts_with("http://") || src.starts_with("https://")
                        || src.starts_with("gh:") || src.starts_with("github:") || src.starts_with("npm:")
                        || (!src.starts_with('/') && !src.starts_with("./") && !src.starts_with("../") && !local_candidate.exists());
                    if is_remote && !ctx.network_allowed {
                        return err_tool("network_denied", "Network access is disabled; cannot install remote plugin.");
                    }
                    if !is_remote {
                        let in_workspace = nola_tools::path_within_workspace(&self.suite.workspace_root, &local_candidate);
                        let has_explicit_manifest = local_candidate.is_file()
                            || local_candidate.join("nola-plugin.json").is_file()
                            || local_candidate.join("package.json").is_file();
                        if crate::data_sources::is_sensitive_local_path(&local_candidate)
                            || (!in_workspace && !has_explicit_manifest)
                        {
                            return err_tool("workspace_boundary_denied", format!("local plugin source escapes workspace or targets a sensitive path: {src}"));
                        }
                    }
                    let req_runtime = a.str_or("runtime", "auto");
                    let default_profile = match req_runtime { "pi" => "pi", "dsh" => "web", "auto" | "" => "", _ => "native" };
                    match install_plugin_package(&self.suite.store, &self.suite.workspace_root, req_runtime, a.str_or("profile", default_profile), source) {
                        Ok(rec) => ok_val(&rec, format!("Installed plugin '{}'", rec.name)),
                        Err(e) => err_tool("plugin_install_error", e),
                    }
                }
            },
            "test" => match a.req_str("id") {
                Err(e) => e,
                Ok(id) => {
                    let report = test_plugin(&self.suite.store, &self.suite.workspace_root, id);
                    if report["ok"].as_bool() == Some(true) {
                        let count = report["pages"].as_array().map_or(0, Vec::len);
                        ok_json(report, format!("Verified plugin '{id}' ({count} interactive page(s) discovered)"))
                    } else {
                        let msg = report["errors"].as_array().and_then(|arr| arr.first()).and_then(Value::as_str).unwrap_or("plugin smoke test failed").to_string();
                        ToolExecutionResult::err_structured("plugin_test_failed", msg, Some(report))
                    }
                }
            },
            "reconcile" => {
                let summary = reconcile_enabled_plugins(&self.suite.store, &self.suite.workspace_root);
                ok_val(&summary, format!("Reconciled {} enabled plugin(s)", summary.enabled_plugins.len()))
            }
            "list" => match self.suite.store.list_module_records::<PluginRecord>(KIND_PLUGIN) {
                Ok(records) => {
                    let plugins: Vec<Value> = records.into_iter().map(|mut rec| {
                        rec.capabilities.retain(|c| c != "dsh_cli_available:false");
                        let skill_root = plugin_root_dir_from_entry(&rec.entry_path, &rec.id);
                        let skills = skill_root.as_deref().map(discover_dir_skills).unwrap_or_default();
                        json!({
                            "id": rec.id, "name": rec.name, "version": rec.version, "entry_path": rec.entry_path,
                            "enabled": rec.enabled, "native_compat": true, "skills": skills, "capabilities": rec.capabilities,
                        })
                    }).collect();
                    let count = plugins.len();
                    ok_json(json!({"count": count, "plugins": plugins}), format!("Listed {count} plugin(s)"))
                }
                Err(e) => err_tool("plugin_error", e.to_string()),
            },
            "catalog" => ok_json(list_harness_plugins(Some(&self.suite.store), &self.suite.workspace_root), "Loaded harness plugin catalog"),
            "pages" => {
                let pages = list_plugin_pages(&self.suite.store, &self.suite.workspace_root);
                ok_json(json!({"count": pages.len(), "pages": pages}), format!("Discovered {} interactive plugin page(s)", pages.len()))
            }
            "providers" => {
                let providers = list_plugin_model_providers(&self.suite.store, &self.suite.workspace_root);
                ok_json(json!({"count": providers.len(), "providers": providers}), format!("Discovered {} plugin model provider(s)", providers.len()))
            }
            "delete" => match a.req_str("id") {
                Err(e) => e,
                Ok(id) => match remove_plugin_package(&self.suite, id) {
                    Ok(deleted) => ok_json(json!({"id": id, "deleted": deleted}), format!("Deleted plugin '{id}'")),
                    Err(e) => err_tool("plugin_error", e.to_string()),
                },
            },
            other => unsupported_action("plugin", other),
        }
    }
}
