// SPDX-License-Identifier: Apache-2.0
//! Host execution backend discovery and usage/quota probing for CLI, Web, and native clients.
use nola_modules::local_models_plugins::find_binary_on_path;
use nola_types::{
    extract_semver, is_supported_external_agent, semver_at_least, ExternalAgentId,
    ExternalAgentSpec, SUPPORTED_EXTERNAL_AGENTS,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE_CACHE_TTL: Duration = Duration::from_secs(60);
/// Whole-snapshot TTL for `query_usage` responses (avoids repeated CLI/binary/catalog probes on page mounts).
const QUERY_USAGE_SNAPSHOT_TTL: Duration = Duration::from_secs(30);
/// Antigravity `agy usage` makes upstream quota calls; cache for 10 minutes
/// (matching Magpie's `agyAutoReadEvery`) to avoid excessive polling.
const AGY_USAGE_CACHE_TTL: Duration = Duration::from_secs(600);
/// Minimum `agy` CLI version that ships the read-only `agy usage --json` subcommand.
const AGY_USAGE_CMD_MIN_VERSION: &str = "1.5.22";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BinaryStamp {
    canonical_path: PathBuf,
    size: u64,
    mtime_nanos: u128,
}

fn version_cache() -> &'static Mutex<HashMap<BinaryStamp, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn build_windows_safe_command(bin_path: &Path) -> std::process::Command {
    #[cfg(windows)]
    {
        let mut cmd = if let Some((node_exe, script_js)) =
            nola_modules::local_models_plugins::unwrap_windows_npm_cmd_shim(bin_path)
        {
            let mut c = std::process::Command::new(node_exe);
            c.arg(script_js);
            c
        } else {
            std::process::Command::new(bin_path)
        };
        nola_modules::local_models_plugins::hide_console_window(&mut cmd);
        cmd
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(bin_path)
    }
}

fn terminate_child_process_group(pid: u32, child: &mut std::process::Child, wait_for_exit: bool) {
    #[cfg(unix)]
    {
        let pgid = pid as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            for _ in 0..10 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let mut kill_cmd = std::process::Command::new("taskkill");
        nola_modules::local_models_plugins::hide_console_window(&mut kill_cmd);
        let _ = kill_cmd
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;

    let _ = child.kill();
    if wait_for_exit {
        let _ = child.wait();
    }
}

fn run_command_with_timeout(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut cmd = build_windows_safe_command(bin);
    apply_real_user_env(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let child_pid = child.id();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    terminate_child_process_group(child_pid, &mut child, true);
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    let out_bytes = stdout_handle.join().unwrap_or_default();
    let err_bytes = stderr_handle.join().unwrap_or_default();
    status?;
    let mut combined = String::from_utf8_lossy(&out_bytes).into_owned();
    if combined.trim().is_empty() && !err_bytes.is_empty() {
        combined = String::from_utf8_lossy(&err_bytes).into_owned();
    }
    Some(combined)
}

/// Stat-stamped per-binary CLI version probe (`(canonical_path, size, mtime_nanos)`).
/// Avoids repeated subprocess spawns while auto-invalidating on binary upgrades.
fn probe_binary_version(bin: &Path) -> Option<String> {
    let real = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    let meta = std::fs::metadata(&real).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stamp = BinaryStamp {
        canonical_path: real,
        size: meta.len(),
        mtime_nanos,
    };
    if let Ok(guard) = version_cache().lock() {
        if let Some(cached) = guard.get(&stamp) {
            return cached.clone();
        }
    }
    let probed = run_command_with_timeout(bin, &["--version"], Duration::from_secs(2))
        .and_then(|out| extract_semver(&out));
    if let Ok(mut guard) = version_cache().lock() {
        guard.insert(stamp, probed.clone());
    }
    probed
}

fn agy_app_gateway_enabled() -> bool {
    let Some(home) = home_dir() else {
        return true;
    };
    let path = home.join(".gemini/config/config.json");
    match std::fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.pointer("/gateway/enabled").and_then(Value::as_bool))
            .unwrap_or(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn parse_agy_usage_json(v: &Value) -> Value {
    let groups = v
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut buckets_out = Vec::new();
    let mut min_remaining: Option<u64> = None;
    let mut summary_parts = Vec::new();
    let mut reset_at: Option<String> = None;

    for group in &groups {
        let group_name = group["name"].as_str().unwrap_or("Models");
        let short_group = group_name.split_whitespace().next().unwrap_or(group_name);
        let Some(buckets) = group["buckets"].as_array() else {
            continue;
        };
        let mut group_parts = Vec::new();
        for b in buckets {
            let Some(frac) = b["remaining_fraction"].as_f64() else {
                continue;
            };
            let rem = (frac.clamp(0.0, 1.0) * 100.0).round() as u64;
            let win = b["window"].as_str().unwrap_or("");
            let rt = b["reset_time"]
                .as_str()
                .filter(|s| !s.is_empty() && !s.starts_with("1970-01-01"))
                .map(ToString::to_string);
            if min_remaining.is_none_or(|cur| rem < cur) {
                min_remaining = Some(rem);
                reset_at = rt.clone();
            }
            if !win.is_empty() {
                group_parts.push(format!("{rem}% ({win})"));
            }
            buckets_out.push(json!({
                "id": b["id"].as_str().unwrap_or(""),
                "group": group_name,
                "window": win,
                "remaining_percent": rem,
                "reset_time": rt
            }));
        }
        if !group_parts.is_empty() && summary_parts.len() < 2 {
            summary_parts.push(format!("{short_group}: {}", group_parts.join(" · ")));
        }
    }

    if let Some(rem) = min_remaining {
        let used = 100u64.saturating_sub(rem);
        json!({
            "available": true,
            "source": "agy_usage_cli",
            "used_percent": used,
            "remaining_percent": rem,
            "reset_at": reset_at,
            "summary": summary_parts.join(" | "),
            "buckets": buckets_out,
            "queried_at_ms": now_ms()
        })
    } else {
        json!({
            "available": true,
            "source": "antigravity_local",
            "summary": "Local CLI",
            "queried_at_ms": now_ms()
        })
    }
}

fn resolve_agent_binary(spec: &ExternalAgentSpec) -> Option<PathBuf> {
    spec.binary_env_override
        .and_then(|env_key| std::env::var(env_key).ok())
        .and_then(|p| find_binary_on_path(&p))
        .or_else(|| find_binary_on_path(spec.binary_name))
}

/// Canonical execution-backend catalog owned by Rust Core (`nola_types::SUPPORTED_EXTERNAL_AGENTS`)
/// so all 5 platforms render identical runtime choices without hardcoding backend lists.
pub fn execution_backend_catalog() -> Vec<Value> {
    static CATALOG_CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>)>>> = OnceLock::new();
    let cache = CATALOG_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((captured_at, cached)) = guard.as_ref() {
            if captured_at.elapsed() < Duration::from_secs(30) {
                return cached.clone();
            }
        }
    }
    let mut out = Vec::with_capacity(1 + SUPPORTED_EXTERNAL_AGENTS.len());
    out.push(json!({
        "id": "nola",
        "display_name": "Nola",
        "kind": "builtin",
        "installed": true
    }));
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        out.push(json!({
            "id": spec.canonical_id,
            "display_name": spec.display_name,
            "kind": "external_cli",
            "installed": resolve_agent_binary(spec).is_some()
        }));
    }
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), out.clone()));
    }
    out
}

fn usage_cache() -> &'static Mutex<HashMap<String, (Instant, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn home_dir() -> Option<PathBuf> {
    if let Some(real) = std::env::var_os("NOLA_REAL_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(real));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let s = home.to_string_lossy();
        // macOS Nola isolates its bundled runtime with HOME=.../Library/Application Support/Nola/Runtime/Home.
        // External CLIs (codex, claude, agy, opencode) store their auth & model caches in the real user home.
        if let Some((prefix, _)) = s.split_once("/Library/Application Support/Nola/") {
            if !prefix.is_empty() {
                return Some(PathBuf::from(prefix));
            }
        }
        return Some(PathBuf::from(home));
    }
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn apply_real_user_env(cmd: &mut std::process::Command) {
    if let Some(real_home) = home_dir() {
        cmd.env("HOME", &real_home);
        for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            if let Some(val) = std::env::var_os(key) {
                if val
                    .to_string_lossy()
                    .contains("/Library/Application Support/Nola/")
                {
                    cmd.env_remove(key);
                }
            }
        }
    }
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".codex")))
}

struct ExternalCatalogInfo {
    models: Value,
    default_model_id: Option<String>,
    default_reasoning_effort: Option<String>,
}

fn agy_models_cache() -> &'static Mutex<Option<(Instant, Vec<Value>, Option<String>)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>, Option<String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn parse_toml_top_level_string(raw: &str, key: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let val = rhs.split('#').next().unwrap_or("").trim();
        let unquoted = val
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(val)
            .trim();
        if !unquoted.is_empty() {
            return Some(unquoted.to_string());
        }
    }
    None
}

fn codex_catalog_info() -> ExternalCatalogInfo {
    let config_raw = codex_home()
        .and_then(|p| std::fs::read_to_string(p.join("config.toml")).ok());
    let default_model_id = config_raw
        .as_deref()
        .and_then(|raw| parse_toml_top_level_string(raw, "model"));
    let default_reasoning_effort = config_raw
        .as_deref()
        .and_then(|raw| parse_toml_top_level_string(raw, "model_reasoning_effort"));
    let custom_provider = config_raw
        .as_deref()
        .and_then(|raw| parse_toml_top_level_string(raw, "model_provider"))
        .filter(|p| !p.eq_ignore_ascii_case("openai"));

    let mut custom_models: Vec<String> = Vec::new();
    if let Some(ref m) = default_model_id {
        custom_models.push(m.clone());
    }
    if let Some(ref raw) = config_raw {
        let mut in_profiles = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') {
                in_profiles = trimmed.starts_with("[profiles.");
                continue;
            }
            if in_profiles {
                if let Some((lhs, rhs)) = trimmed.split_once('=') {
                    if lhs.trim() == "model" {
                        let val = rhs.split('#').next().unwrap_or("").trim();
                        let unquoted = val
                            .strip_prefix('"')
                            .and_then(|s| s.strip_suffix('"'))
                            .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                            .unwrap_or(val)
                            .trim();
                        if !unquoted.is_empty() && !custom_models.iter().any(|x| x == unquoted) {
                            custom_models.push(unquoted.to_string());
                        }
                    }
                }
            }
        }
    }

    let cache = codex_home()
        .and_then(|p| std::fs::File::open(p.join("models_cache.json")).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok());
    let mut models: Vec<Value> = if custom_provider.is_some() && !custom_models.is_empty() {
        custom_models
            .iter()
            .map(|id| {
                json!({
                    "id": id,
                    "display_name": id,
                    "is_default": default_model_id.as_deref() == Some(id.as_str()),
                    "supports_reasoning": true,
                    "reasoning_efforts": ["low", "medium", "high"],
                    "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium"),
                    "context_window": Value::Null
                })
            })
            .collect()
    } else {
        cache
            .as_ref()
            .and_then(|v| v["models"].as_array())
            .into_iter()
            .flatten()
            .filter(|v| v["visibility"] == "list")
            .filter_map(|v| {
                let id = v["slug"].as_str()?;
                let efforts: Vec<String> = v["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        item.as_str()
                            .or_else(|| item["effort"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .collect();
                let model_default_effort = v["default_reasoning_level"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                Some(json!({
                    "id": id,
                    "display_name": v["display_name"].as_str().or(Some(id))?,
                    "is_default": default_model_id.as_deref() == Some(id),
                    "supports_reasoning": !efforts.is_empty(),
                    "reasoning_efforts": efforts,
                    "default_reasoning_effort": model_default_effort,
                    "context_window": v["context_window"].as_u64()
                }))
            })
            .collect()
    };
    if custom_provider.is_none() {
        for id in custom_models {
            if !models.iter().any(|m| m["id"].as_str() == Some(id.as_str())) {
                models.insert(
                    0,
                    json!({
                        "id": id,
                        "display_name": id,
                        "is_default": default_model_id.as_deref() == Some(id.as_str()),
                        "supports_reasoning": true,
                        "reasoning_efforts": ["low", "medium", "high"],
                        "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium"),
                        "context_window": Value::Null
                    }),
                );
            }
        }
    }
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort,
    }
}

fn claude_catalog_info() -> ExternalCatalogInfo {
    let load_json = |rel: &str| {
        home_dir()
            .and_then(|h| std::fs::read_to_string(h.join(rel)).ok())
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    };
    let settings = load_json(".claude/settings.json");
    let local_settings = load_json(".claude/settings.local.json");
    let get_str = |key: &str| -> Option<String> {
        local_settings
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .or_else(|| {
                settings
                    .as_ref()
                    .and_then(|v| v.get(key))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    let get_env = |key: &str| -> Option<String> {
        local_settings
            .as_ref()
            .and_then(|v| v.pointer(&format!("/env/{key}")))
            .and_then(Value::as_str)
            .or_else(|| {
                settings
                    .as_ref()
                    .and_then(|v| v.pointer(&format!("/env/{key}")))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };

    let custom_base_url = get_env("ANTHROPIC_BASE_URL").filter(|u| {
        let lower = u.to_ascii_lowercase();
        !lower.contains("api.anthropic.com")
    });
    let default_model_id = get_str("model")
        .or_else(|| get_env("ANTHROPIC_MODEL"))
        .or_else(|| get_env("ANTHROPIC_DEFAULT_SONNET_MODEL"));
    let default_reasoning_effort = get_str("effortLevel").or_else(|| get_str("effort"));
    let efforts = ["low", "medium", "high", "xhigh", "max"];

    let mut custom_models: Vec<String> = Vec::new();
    for candidate in [
        default_model_id.clone(),
        get_env("ANTHROPIC_MODEL"),
        get_env("ANTHROPIC_DEFAULT_OPUS_MODEL"),
        get_env("ANTHROPIC_DEFAULT_SONNET_MODEL"),
        get_env("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
        get_env("ANTHROPIC_SMALL_FAST_MODEL"),
    ]
    .into_iter()
    .flatten()
    {
        if !custom_models.iter().any(|x| x == &candidate) {
            custom_models.push(candidate);
        }
    }

    let models: Vec<Value> = if custom_base_url.is_some() && !custom_models.is_empty() {
        // Custom Anthropic-compatible provider configured via `~/.claude/settings.json`:
        // expose the real configured models instead of hardcoded official Claude aliases.
        custom_models
            .into_iter()
            .map(|id| {
                json!({
                    "id": id,
                    "display_name": id,
                    "is_default": default_model_id.as_deref() == Some(id.as_str()),
                    "supports_reasoning": true,
                    "reasoning_efforts": efforts,
                    "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
                })
            })
            .collect()
    } else {
        let mut list = vec![
            json!({
                "id": "opus",
                "display_name": "Claude Opus",
                "is_default": default_model_id.as_deref() == Some("opus"),
                "supports_reasoning": true,
                "reasoning_efforts": efforts,
                "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
            }),
            json!({
                "id": "sonnet",
                "display_name": "Claude Sonnet",
                "is_default": default_model_id.as_deref() == Some("sonnet"),
                "supports_reasoning": true,
                "reasoning_efforts": efforts,
                "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
            }),
            json!({
                "id": "haiku",
                "display_name": "Claude Haiku",
                "is_default": default_model_id.as_deref() == Some("haiku"),
                "supports_reasoning": true,
                "reasoning_efforts": efforts,
                "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("low")
            }),
        ];
        for custom in custom_models.into_iter().rev() {
            if !["opus", "sonnet", "haiku"].contains(&custom.as_str()) {
                list.insert(
                    0,
                    json!({
                        "id": custom,
                        "display_name": custom,
                        "is_default": default_model_id.as_deref() == Some(custom.as_str()),
                        "supports_reasoning": true,
                        "reasoning_efforts": efforts,
                        "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
                    }),
                );
            }
        }
        list
    };
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort,
    }
}

fn antigravity_catalog_info(bin: Option<&Path>) -> ExternalCatalogInfo {
    let settings = home_dir()
        .and_then(|h| std::fs::read_to_string(h.join(".gemini/antigravity-cli/settings.json")).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let mut default_model_id = settings
        .as_ref()
        .and_then(|v| v["model"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let default_reasoning_effort = settings
        .as_ref()
        .and_then(|v| {
            v["effort"]
                .as_str()
                .or_else(|| v["thinkingLevel"].as_str())
                .or_else(|| v["reasoningEffort"].as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let efforts = ["low", "medium", "high", "xhigh", "max"];
    let cached = agy_models_cache()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .filter(|(ts, _, _)| ts.elapsed() < Duration::from_secs(300))
                .map(|(_, models, cur)| (models.clone(), cur.clone()))
        });
    let (models, probed_current) = if let Some(hit) = cached {
        hit
    } else if let Some(bin_path) = bin {
        let probe = nola_llm::discover_agy_models(bin_path.to_str());
        let list: Vec<Value> = probe
            .models
            .into_iter()
            .map(|m| {
                let is_def = probe.current_model.as_deref() == Some(m.model_id.as_str())
                    || default_model_id.as_deref() == Some(m.model_id.as_str());
                json!({
                    "id": m.model_id,
                    "display_name": if m.display_name.trim().is_empty() { m.model_id.clone() } else { m.display_name },
                    "is_default": is_def,
                    "supports_reasoning": true,
                    "reasoning_efforts": efforts,
                    "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
                })
            })
            .collect();
        if let Ok(mut guard) = agy_models_cache().lock() {
            *guard = Some((Instant::now(), list.clone(), probe.current_model.clone()));
        }
        (list, probe.current_model)
    } else {
        (Vec::new(), None)
    };
    if default_model_id.is_none() {
        default_model_id = probed_current;
    }
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort,
    }
}

fn opencode_models_cache() -> &'static Mutex<HashMap<BinaryStamp, Vec<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, Vec<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn binary_stamp(bin: &Path) -> Option<BinaryStamp> {
    let real = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    let meta = std::fs::metadata(&real).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(BinaryStamp {
        canonical_path: real,
        size: meta.len(),
        mtime_nanos,
    })
}

fn strip_jsonc_comments(raw: &str) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push(b'"');
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn probe_opencode_models(bin: &Path) -> Vec<String> {
    if let Some(stamp) = binary_stamp(bin) {
        if let Ok(guard) = opencode_models_cache().lock() {
            if let Some(cached) = guard.get(&stamp) {
                return cached.clone();
            }
        }
        let probed = run_command_with_timeout(bin, &["models"], Duration::from_secs(5))
            .map(|out| {
                out.lines()
                    .map(str::trim)
                    .filter(|line| {
                        !line.is_empty()
                            && !line.starts_with("http")
                            && !line.contains(' ')
                            && line.contains('/')
                    })
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if let Ok(mut guard) = opencode_models_cache().lock() {
            guard.insert(stamp, probed.clone());
        }
        return probed;
    }
    Vec::new()
}

fn opencode_catalog_info(bin: Option<&Path>) -> ExternalCatalogInfo {
    let cfg = home_dir().and_then(|h| {
        for rel in [".config/opencode/opencode.json", ".config/opencode/opencode.jsonc"] {
            if let Ok(raw) = std::fs::read_to_string(h.join(rel)) {
                if let Ok(v) = serde_json::from_str::<Value>(&strip_jsonc_comments(&raw)) {
                    return Some(v);
                }
            }
        }
        None
    });
    let default_model_id = cfg
        .as_ref()
        .and_then(|v| v["model"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let efforts = ["minimal", "low", "medium", "high", "max"];
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    if let Some(providers) = cfg.as_ref().and_then(|c| c.get("provider")).and_then(Value::as_object) {
        for (prov_id, prov_val) in providers {
            if let Some(prov_models) = prov_val.get("models").and_then(Value::as_object) {
                for (model_id, model_val) in prov_models {
                    let full_id = format!("{prov_id}/{model_id}");
                    if !seen.insert(full_id.clone()) {
                        continue;
                    }
                    let display = model_val
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(model_id);
                    models.push(json!({
                        "id": full_id,
                        "display_name": display,
                        "is_default": default_model_id.as_deref() == Some(full_id.as_str()),
                        "supports_reasoning": true,
                        "reasoning_efforts": efforts,
                        "default_reasoning_effort": Value::Null,
                        "context_window": model_val.pointer("/limit/context").and_then(Value::as_u64)
                    }));
                }
            }
        }
    }
    if let Some(bin_path) = bin {
        for full_id in probe_opencode_models(bin_path) {
            if !seen.insert(full_id.clone()) {
                continue;
            }
            let display = full_id.split('/').nth(1).unwrap_or(&full_id);
            models.push(json!({
                "id": full_id,
                "display_name": display,
                "is_default": default_model_id.as_deref() == Some(full_id.as_str()),
                "supports_reasoning": true,
                "reasoning_efforts": efforts,
                "default_reasoning_effort": Value::Null,
                "context_window": Value::Null
            }));
        }
    }
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort: None,
    }
}

fn dsh_models_cache() -> &'static Mutex<HashMap<BinaryStamp, (Option<String>, Vec<(String, String)>)>> {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, (Option<String>, Vec<(String, String)>)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dsh_catalog_info(bin: Option<&Path>) -> ExternalCatalogInfo {
    let mut default_model_id: Option<String> = None;
    let mut discovered: Vec<(String, String)> = Vec::new();
    if let Some(bin_path) = bin {
        if let Some(stamp) = binary_stamp(bin_path) {
            let cached = dsh_models_cache()
                .lock()
                .ok()
                .and_then(|g| g.get(&stamp).cloned());
            if let Some((def, list)) = cached {
                default_model_id = def;
                discovered = list;
            } else {
                if let Some(out) = run_command_with_timeout(
                    bin_path,
                    &["--profile", "headless", "--dump-config"],
                    Duration::from_secs(5),
                ) {
                    let mut in_default_model = false;
                    for raw_line in out.lines() {
                        let trimmed = raw_line.trim();
                        if trimmed.starts_with("- id:") {
                            in_default_model = trimmed.contains("agent-default-model");
                            continue;
                        }
                        if in_default_model && trimmed.starts_with("model:") {
                            let val = trimmed
                                .trim_start_matches("model:")
                                .trim()
                                .trim_matches(|c| c == '\'' || c == '"');
                            if !val.is_empty() {
                                default_model_id = Some(val.to_string());
                            }
                            in_default_model = false;
                        }
                    }
                }
                for (id, label) in [
                    ("deepseek-flash", "DeepSeek-V4.1-Flash"),
                    ("deepseek-v4-pro", "DeepSeek-V4-Pro"),
                ] {
                    discovered.push((id.to_string(), label.to_string()));
                }
                if let Some(ref def) = default_model_id {
                    if !discovered.iter().any(|(id, _)| id == def) {
                        discovered.insert(0, (def.clone(), def.clone()));
                    }
                }
                if let Ok(mut guard) = dsh_models_cache().lock() {
                    guard.insert(stamp, (default_model_id.clone(), discovered.clone()));
                }
            }
        }
    }
    let resolved_default = default_model_id
        .or_else(|| discovered.first().map(|(id, _)| id.clone()))
        .or_else(|| Some("deepseek-flash".to_string()));
    let efforts = ["low", "medium", "high"];
    let models: Vec<Value> = discovered
        .into_iter()
        .map(|(id, display)| {
            json!({
                "id": id,
                "display_name": display,
                "is_default": resolved_default.as_deref() == Some(id.as_str()),
                "supports_reasoning": true,
                "reasoning_efforts": efforts,
                "default_reasoning_effort": Value::Null,
                "context_window": Value::Null
            })
        })
        .collect();
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id: resolved_default,
        default_reasoning_effort: None,
    }
}

fn catalog_info_for(agent: ExternalAgentId, bin: Option<&Path>) -> ExternalCatalogInfo {
    if bin.is_none() {
        return ExternalCatalogInfo {
            models: json!([]),
            default_model_id: None,
            default_reasoning_effort: None,
        };
    }
    match agent {
        ExternalAgentId::Codex => codex_catalog_info(),
        ExternalAgentId::ClaudeCode => claude_catalog_info(),
        ExternalAgentId::Antigravity => antigravity_catalog_info(bin),
        ExternalAgentId::OpenCode => opencode_catalog_info(bin),
        ExternalAgentId::Dsh => dsh_catalog_info(bin),
    }
}

fn format_window_label(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d", (secs + 43_200) / 86_400)
    } else if secs >= 3_600 {
        format!("{}h", (secs + 1_800) / 3_600)
    } else {
        format!("{}m", (secs + 30) / 60)
    }
}

fn capitalize_plan(plan: &str) -> String {
    let trimmed = plan.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn shared_http_client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| format!("http client init failed: {e}"))?;
    let _ = CLIENT.set(client);
    CLIENT
        .get()
        .ok_or_else(|| "http client init failed".to_string())
}

fn http_get_json(url: &str, headers: &[(&str, &str)]) -> Result<Value, String> {
    let client = shared_http_client()?;
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = req.send().map_err(|e| format!("request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .map_err(|e| format!("invalid JSON: {e}"))
}

pub(crate) fn parse_codex_wham_usage(data: &Value) -> Value {
    let plan_type = data["plan_type"].as_str().unwrap_or("").to_string();
    let rl = &data["rate_limit"];
    let allowed = rl["allowed"].as_bool().unwrap_or(true);
    let limit_reached = rl["limit_reached"].as_bool().unwrap_or(false);
    let pw = &rl["primary_window"];
    let used_percent = pw["used_percent"]
        .as_f64()
        .or_else(|| pw["used_percent"].as_u64().map(|v| v as f64));
    let remaining_percent = used_percent.map(|u| (100.0 - u).clamp(0.0, 100.0).round() as u64);
    let window_seconds = pw["limit_window_seconds"].as_u64();
    let reset_after_seconds = pw["reset_after_seconds"].as_u64();
    let reset_at = pw["reset_at"].as_i64();

    let credits = &data["credits"];
    let has_credits = credits["has_credits"].as_bool().unwrap_or(false);
    let unlimited = credits["unlimited"].as_bool().unwrap_or(false);
    let balance = credits["balance"]
        .as_str()
        .map(ToString::to_string)
        .or_else(|| credits["balance"].as_f64().map(|v| format!("{v:.2}")));

    let mut summary_parts: Vec<String> = Vec::new();
    let plan_cap = capitalize_plan(&plan_type);
    if !plan_cap.is_empty() {
        summary_parts.push(plan_cap);
    }
    if unlimited {
        summary_parts.push("Unlimited".to_string());
    } else if let Some(rem) = remaining_percent {
        if let Some(ws) = window_seconds {
            summary_parts.push(format!("{rem}% left ({})", format_window_label(ws)));
        } else {
            summary_parts.push(format!("{rem}% left"));
        }
    }
    if has_credits {
        if let Some(ref bal) = balance {
            if bal != "0" && bal != "0.00" {
                summary_parts.push(format!("Credits: {bal}"));
            }
        }
    }
    let summary = if summary_parts.is_empty() {
        "Connected".to_string()
    } else {
        summary_parts.join(" · ")
    };

    json!({
        "available": true,
        "source": "chatgpt_wham_usage",
        "plan_type": if plan_type.is_empty() { Value::Null } else { json!(plan_type) },
        "allowed": allowed,
        "limit_reached": limit_reached,
        "used_percent": used_percent.map(|u| u.round() as u64),
        "remaining_percent": remaining_percent,
        "window_seconds": window_seconds,
        "reset_after_seconds": reset_after_seconds,
        "reset_at": reset_at,
        "has_credits": has_credits,
        "unlimited": unlimited,
        "credits_balance": balance,
        "summary": summary,
        "queried_at_ms": now_ms()
    })
}

fn query_codex_usage() -> Value {
    let auth_path = match codex_home() {
        Some(dir) => dir.join("auth.json"),
        None => {
            return json!({
                "available": false,
                "source": "chatgpt_wham_usage",
                "error": "CODEX_HOME not found",
                "queried_at_ms": now_ms()
            });
        }
    };
    let auth = std::fs::read_to_string(&auth_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let Some(auth) = auth else {
        return json!({
            "available": false,
            "source": "chatgpt_wham_usage",
            "error": "Codex not signed in (~/.codex/auth.json missing)",
            "queried_at_ms": now_ms()
        });
    };
    let token = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let account_id = auth
        .pointer("/tokens/account_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());

    let Some(token) = token else {
        let has_api_key = auth["OPENAI_API_KEY"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty());
        return json!({
            "available": has_api_key,
            "source": "codex_api_key",
            "summary": if has_api_key { "API Key" } else { "Not signed in" },
            "queried_at_ms": now_ms()
        });
    };

    let bearer = format!("Bearer {token}");
    let mut headers: Vec<(&str, &str)> = vec![
        ("Authorization", &bearer),
        ("User-Agent", "codex_cli_rs/0.174.0"),
        ("Accept", "application/json"),
    ];
    if let Some(acc) = account_id {
        headers.push(("ChatGPT-Account-Id", acc));
    }
    match http_get_json("https://chatgpt.com/backend-api/wham/usage", &headers) {
        Ok(data) => parse_codex_wham_usage(&data),
        Err(err) => json!({
            "available": false,
            "source": "chatgpt_wham_usage",
            "error": err,
            "queried_at_ms": now_ms()
        }),
    }
}

pub(crate) fn parse_claude_oauth_usage(data: &Value) -> Value {
    let window = data
        .get("five_hour")
        .filter(|v| v.is_object())
        .or_else(|| data.get("seven_day").filter(|v| v.is_object()));
    let is_five_hour = data.get("five_hour").is_some_and(|v| v.is_object());
    let used = window.and_then(|w| w["utilization"].as_f64());
    let remaining = used.map(|u| (100.0 - u).clamp(0.0, 100.0).round() as u64);
    let window_secs = if is_five_hour { 18_000u64 } else { 604_800u64 };
    let summary = match remaining {
        Some(rem) => format!("{rem}% left ({})", format_window_label(window_secs)),
        None => "Connected".to_string(),
    };
    json!({
        "available": true,
        "source": "anthropic_oauth_usage",
        "allowed": remaining.map(|r| r > 0).unwrap_or(true),
        "limit_reached": remaining == Some(0),
        "used_percent": used.map(|u| u.round() as u64),
        "remaining_percent": remaining,
        "window_seconds": window_secs,
        "summary": summary,
        "queried_at_ms": now_ms()
    })
}

fn query_claude_usage() -> Value {
    let Some(home) = home_dir() else {
        return json!({"available": false, "source": "claude_local", "queried_at_ms": now_ms()});
    };
    let claude_dir = home.join(".claude");
    if let Some(creds) = std::fs::read_to_string(claude_dir.join(".credentials.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    {
        if let Some(tok) = creds
            .pointer("/claudeAiOauth/accessToken")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let bearer = format!("Bearer {tok}");
            let headers = [
                ("Authorization", bearer.as_str()),
                ("anthropic-beta", "oauth-2025-04-20"),
                ("Accept", "application/json"),
            ];
            if let Ok(data) = http_get_json("https://api.anthropic.com/api/oauth/usage", &headers) {
                return parse_claude_oauth_usage(&data);
            }
        }
    }
    let has_settings_key = std::fs::read_to_string(claude_dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| {
            v.pointer("/env/ANTHROPIC_API_KEY")
                .or_else(|| v.pointer("/env/ANTHROPIC_AUTH_TOKEN"))
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
        })
        .unwrap_or(false);
    json!({
        "available": has_settings_key || claude_dir.exists(),
        "source": if has_settings_key { "claude_api_key" } else { "claude_local" },
        "summary": if has_settings_key { "API Key" } else { "Local CLI" },
        "queried_at_ms": now_ms()
    })
}

fn query_antigravity_usage(bin: Option<&Path>, version: Option<&str>) -> Value {
    let Some(bin_path) = bin else {
        return json!({
            "available": false,
            "source": "antigravity_local",
            "queried_at_ms": now_ms()
        });
    };
    let can_run_usage = version.is_some_and(|v| semver_at_least(v, AGY_USAGE_CMD_MIN_VERSION))
        && !agy_app_gateway_enabled();
    if can_run_usage {
        if let Some(raw) =
            run_command_with_timeout(bin_path, &["usage", "--json"], Duration::from_secs(6))
        {
            if let Ok(parsed) = serde_json::from_str::<Value>(raw.trim()) {
                return parse_agy_usage_json(&parsed);
            }
        }
    }
    json!({
        "available": true,
        "source": "antigravity_local",
        "summary": "Local CLI",
        "queried_at_ms": now_ms()
    })
}

fn query_opencode_usage(available: bool) -> Value {
    if !available {
        return json!({
            "available": false,
            "source": "opencode_local",
            "queried_at_ms": now_ms()
        });
    }
    json!({
        "available": true,
        "source": "opencode_local",
        "summary": "Local CLI",
        "queried_at_ms": now_ms()
    })
}

fn query_dsh_usage(available: bool) -> Value {
    if !available {
        return json!({
            "available": false,
            "source": "dsh_local",
            "queried_at_ms": now_ms()
        });
    }
    json!({
        "available": true,
        "source": "dsh_local",
        "summary": "Local CLI",
        "queried_at_ms": now_ms()
    })
}

fn cached_usage(
    agent: ExternalAgentId,
    bin: Option<&Path>,
    version: Option<&str>,
    force_refresh: bool,
) -> Value {
    let id = agent.as_str();
    let ttl = if agent == ExternalAgentId::Antigravity {
        AGY_USAGE_CACHE_TTL
    } else {
        USAGE_CACHE_TTL
    };
    if !force_refresh {
        if let Ok(guard) = usage_cache().lock() {
            if let Some((ts, val)) = guard.get(id) {
                if ts.elapsed() < ttl {
                    return val.clone();
                }
            }
        }
    }
    let available = bin.is_some();
    let fresh = match agent {
        ExternalAgentId::Codex => query_codex_usage(),
        ExternalAgentId::ClaudeCode => query_claude_usage(),
        ExternalAgentId::Antigravity => query_antigravity_usage(bin, version),
        ExternalAgentId::OpenCode => query_opencode_usage(available),
        ExternalAgentId::Dsh => query_dsh_usage(available),
    };
    if let Ok(mut guard) = usage_cache().lock() {
        guard.insert(id.to_string(), (Instant::now(), fresh.clone()));
    }
    fresh
}

fn query_usage_snapshot_cache(
) -> &'static Mutex<HashMap<Option<ExternalAgentId>, (Instant, Vec<Value>)>> {
    static CACHE: OnceLock<Mutex<HashMap<Option<ExternalAgentId>, (Instant, Vec<Value>)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn query_usage_refresh_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn lookup_query_usage_snapshot(filter_agent: Option<ExternalAgentId>) -> Option<Vec<Value>> {
    let guard = query_usage_snapshot_cache().lock().ok()?;
    if let Some((ts, cached)) = guard.get(&filter_agent) {
        if ts.elapsed() < QUERY_USAGE_SNAPSHOT_TTL {
            return Some(cached.clone());
        }
    }
    if let Some(target) = filter_agent {
        if let Some((ts, all_cached)) = guard.get(&None) {
            if ts.elapsed() < QUERY_USAGE_SNAPSHOT_TTL {
                let target_id = target.as_str();
                let matched: Vec<Value> = all_cached
                    .iter()
                    .filter(|v| v.get("id").and_then(|id| id.as_str()) == Some(target_id))
                    .cloned()
                    .collect();
                if !matched.is_empty() {
                    return Some(matched);
                }
            }
        }
    }
    None
}

pub(crate) fn query_usage(backend_id: Option<&str>, force_refresh: bool) -> Vec<Value> {
    let filter_agent = backend_id.and_then(ExternalAgentId::parse);
    if backend_id.is_some() && filter_agent.is_none() {
        return Vec::new();
    }
    if !force_refresh {
        if let Some(cached) = lookup_query_usage_snapshot(filter_agent) {
            return cached;
        }
    }
    let _refresh_guard = query_usage_refresh_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !force_refresh {
        if let Some(cached) = lookup_query_usage_snapshot(filter_agent) {
            return cached;
        }
    }
    let targets: Vec<&ExternalAgentSpec> = SUPPORTED_EXTERNAL_AGENTS
        .iter()
        .filter(|spec| filter_agent.is_none_or(|target| spec.id == target))
        .collect();
    let results: Vec<Value> = std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|spec| {
                s.spawn(move || {
                    let bin = resolve_agent_binary(spec);
                    let available = bin.is_some();
                    let version = bin.as_deref().and_then(probe_binary_version);
                    let catalog = catalog_info_for(spec.id, bin.as_deref());
                    let usage =
                        cached_usage(spec.id, bin.as_deref(), version.as_deref(), force_refresh);
                    json!({
                        "id": spec.canonical_id,
                        "display_name": spec.display_name,
                        "available": available,
                        "version": version,
                        "default_model_id": catalog.default_model_id,
                        "default_reasoning_effort": catalog.default_reasoning_effort,
                        "models": catalog.models,
                        "install_commands": spec.install_commands(),
                        "usage_quota": usage
                    })
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });
    if let Ok(mut guard) = query_usage_snapshot_cache().lock() {
        if filter_agent.is_none() {
            guard.clear();
        } else {
            guard.remove(&None);
        }
        guard.insert(filter_agent, (Instant::now(), results.clone()));
    }
    results
}

pub(crate) fn inventory(experts_only: bool) -> Vec<Value> {
    inventory_with_usage(experts_only, false)
}

fn nola_inventory_entry() -> Value {
    let ver = env!("CARGO_PKG_VERSION");
    json!({
        "id": "nola",
        "display_name": "Nola",
        "availability": "available",
        "available": true,
        "version": ver,
        "diagnostic": Value::Null,
        "models": [],
        "default_model_id": Value::Null,
        "capabilities": {
            "supports_permission_bridge": true, "streams_text": true, "streams_reasoning": true,
            "streams_tools": true, "supports_resume": true, "supports_cancel": true
        }
    })
}

pub(crate) fn inventory_with_usage(_experts_only: bool, include_usage: bool) -> Vec<Value> {
    if !include_usage {
        static INVENTORY_CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>)>>> = OnceLock::new();
        let cache = INVENTORY_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cache.lock() {
            if let Some((captured_at, cached)) = guard.as_ref() {
                if captured_at.elapsed() < Duration::from_secs(30) {
                    return cached.clone();
                }
            }
        }
        let fresh = compute_inventory_without_usage();
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Instant::now(), fresh.clone()));
        }
        return fresh;
    }
    let usage_entries = query_usage(None, false);
    let mut by_id: HashMap<String, Value> = usage_entries
        .into_iter()
        .filter_map(|entry| {
            let id = entry.get("id")?.as_str()?.to_string();
            Some((id, entry))
        })
        .collect();
    let mut backends = Vec::with_capacity(1 + SUPPORTED_EXTERNAL_AGENTS.len());
    backends.push(nola_inventory_entry());
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        let usage_entry = by_id.remove(spec.canonical_id);
        let available = usage_entry
            .as_ref()
            .and_then(|e| e.get("available"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version = usage_entry
            .as_ref()
            .and_then(|e| e.get("version"))
            .cloned()
            .unwrap_or(Value::Null);
        let diagnostic = if available {
            Value::Null
        } else {
            json!(format!("{} binary not found on PATH", spec.binary_name))
        };
        let models = usage_entry
            .as_ref()
            .and_then(|e| e.get("models"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let default_model_id = usage_entry
            .as_ref()
            .and_then(|e| e.get("default_model_id"))
            .cloned()
            .unwrap_or(Value::Null);
        let default_reasoning_effort = usage_entry
            .as_ref()
            .and_then(|e| e.get("default_reasoning_effort"))
            .cloned()
            .unwrap_or(Value::Null);
        let usage_quota = usage_entry
            .as_ref()
            .and_then(|e| e.get("usage_quota"))
            .cloned()
            .unwrap_or(Value::Null);
        backends.push(json!({
            "id": spec.canonical_id,
            "display_name": spec.display_name,
            "availability": if available { "available" } else { "not_installed" },
            "available": available,
            "version": version,
            "diagnostic": diagnostic,
            "install_commands": spec.install_commands(),
            "models": models,
            "default_model_id": default_model_id,
            "default_reasoning_effort": default_reasoning_effort,
            "capabilities": {
                "supports_permission_bridge": spec.supports_permission_bridge,
                "supports_cancel": spec.supports_cancel,
                "supports_resume": spec.supports_resume
            },
            "usage_quota": usage_quota
        }));
    }
    backends
}

fn compute_inventory_without_usage() -> Vec<Value> {
    let mut backends = vec![nola_inventory_entry()];
    let external_entries: Vec<Value> = std::thread::scope(|s| {
        let handles: Vec<_> = SUPPORTED_EXTERNAL_AGENTS
            .iter()
            .map(|spec| {
                s.spawn(move || {
                    let bin = resolve_agent_binary(spec);
                    let available = bin.is_some();
                    let version = bin.as_deref().and_then(probe_binary_version);
                    let diagnostic = if available {
                        Value::Null
                    } else {
                        json!(format!("{} binary not found on PATH", spec.binary_name))
                    };
                    let catalog = catalog_info_for(spec.id, bin.as_deref());
                    json!({
                        "id": spec.canonical_id,
                        "display_name": spec.display_name,
                        "availability": if available { "available" } else { "not_installed" },
                        "available": available,
                        "version": version,
                        "diagnostic": diagnostic,
                        "install_commands": spec.install_commands(),
                        "models": catalog.models,
                        "default_model_id": catalog.default_model_id,
                        "default_reasoning_effort": catalog.default_reasoning_effort,
                        "capabilities": {
                            "supports_permission_bridge": spec.supports_permission_bridge,
                            "supports_cancel": spec.supports_cancel,
                            "supports_resume": spec.supports_resume
                        }
                    })
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    backends.extend(external_entries);
    backends
}

pub(crate) fn is_external_backend(backend: Option<&str>) -> bool {
    is_supported_external_agent(backend)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExternalAgentStreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    SessionStarted(String),
    ModelReported(String),
    Usage(nola_types::TokenUsage),
    FinalFallback(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub(crate) struct ExternalAgentRunResult {
    pub final_text: String,
    pub reported_model: Option<String>,
    pub session_id: Option<String>,
    pub usage: nola_types::TokenUsage,
    pub cancelled: bool,
}

fn json_u64_any(v: &Value, keys: &[&str]) -> u64 {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_u64))
        .unwrap_or(0)
}

fn parse_usage_object(
    u: &Value,
    input_keys: &[&str],
    output_keys: &[&str],
    cache_read_keys: &[&str],
    cache_write_keys: &[&str],
    reasoning_keys: &[&str],
) -> Option<nola_types::TokenUsage> {
    if !u.is_object() {
        return None;
    }
    let input_tokens = json_u64_any(u, input_keys);
    let output_tokens = json_u64_any(u, output_keys);
    let cache_read_tokens = json_u64_any(u, cache_read_keys);
    let cache_write_tokens = json_u64_any(u, cache_write_keys);
    let reasoning_tokens = json_u64_any(u, reasoning_keys);
    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && reasoning_tokens == 0
    {
        return None;
    }
    Some(nola_types::TokenUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        usage_reported: true,
    })
}

pub(crate) fn external_session_kv_key(conv_id: &str, backend_id: &str) -> String {
    let canonical = ExternalAgentId::parse(backend_id)
        .map(|a| a.as_str())
        .unwrap_or(backend_id);
    format!("conv_ext_session:{conv_id}:{canonical}")
}

pub(crate) fn load_persisted_external_session_id(
    store: &nola_store::Store,
    conv_id: &str,
    backend_id: &str,
) -> Option<String> {
    let key = external_session_kv_key(conv_id, backend_id);
    store
        .get_kv(&key)
        .ok()
        .flatten()
        .and_then(|v| {
            v.as_str()
                .map(ToString::to_string)
                .or_else(|| v.get("session_id").and_then(Value::as_str).map(ToString::to_string))
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn persist_external_session_id(
    store: &nola_store::Store,
    conv_id: &str,
    backend_id: &str,
    session_id: &str,
) {
    let sid = session_id.trim();
    if sid.is_empty() {
        return;
    }
    let key = external_session_kv_key(conv_id, backend_id);
    let _ = store.set_kv(&key, &json!(sid));
}

pub(crate) fn persist_external_turn_usage(
    store: &nola_store::Store,
    conv_id: &str,
    turn_usage: &nola_types::TokenUsage,
) {
    if !turn_usage.usage_reported
        && turn_usage.input_tokens == 0
        && turn_usage.output_tokens == 0
        && turn_usage.cache_read_tokens == 0
        && turn_usage.cache_write_tokens == 0
        && turn_usage.reasoning_tokens == 0
    {
        return;
    }
    let state_key = format!("session_state:{conv_id}");
    let _ = store.with_write_tx(|tx| {
        let mut state = tx.get_kv(&state_key)?.unwrap_or_else(|| json!({}));
        if !state.is_object() {
            state = json!({});
        }
        let mut cumulative: nola_types::TokenUsage = state
            .get("usage")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        cumulative.input_tokens = cumulative.input_tokens.saturating_add(turn_usage.input_tokens);
        cumulative.output_tokens = cumulative.output_tokens.saturating_add(turn_usage.output_tokens);
        cumulative.cache_read_tokens = cumulative
            .cache_read_tokens
            .saturating_add(turn_usage.cache_read_tokens);
        cumulative.cache_write_tokens = cumulative
            .cache_write_tokens
            .saturating_add(turn_usage.cache_write_tokens);
        cumulative.reasoning_tokens = cumulative
            .reasoning_tokens
            .saturating_add(turn_usage.reasoning_tokens);
        cumulative.usage_reported |= turn_usage.usage_reported;
        if let Some(obj) = state.as_object_mut() {
            obj.insert("usage".into(), serde_json::to_value(&cumulative)?);
        }
        tx.set_kv(&state_key, &state)
    });
}

pub(crate) fn parse_external_stream_line(backend: &str, line: &str) -> Vec<ExternalAgentStreamEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return vec![ExternalAgentStreamEvent::TextDelta(format!("{line}\n"))];
    };
    let mut events = Vec::new();
    let Some(agent) = ExternalAgentId::parse(backend) else {
        return events;
    };
    match agent {
        ExternalAgentId::Antigravity => {
            match v["event"].as_str().unwrap_or("") {
                "init" => {
                    if let Some(cid) = v["conversation_id"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::SessionStarted(cid.to_string()));
                    }
                    if let Some(model) = v.pointer("/init/model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ModelReported(model.to_string()));
                    }
                }
                "step_update" => {
                    let su = &v["step_update"];
                    if let Some(td) = su["thinking_delta"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(td.to_string()));
                    }
                    if let Some(td) = su["text_delta"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::TextDelta(td.to_string()));
                    }
                    if let Some(u_val) = su.get("usage").or_else(|| v.get("usage")) {
                        if let Some(usage) = parse_usage_object(
                            u_val,
                            &["inputTokens", "input_tokens"],
                            &["outputTokens", "output_tokens"],
                            &["cachedReadTokens", "cache_read_tokens"],
                            &["cachedWriteTokens", "cache_write_tokens"],
                            &["thoughtTokens", "reasoning_tokens"],
                        ) {
                            events.push(ExternalAgentStreamEvent::Usage(usage));
                        }
                    }
                }
                "result" => {
                    let r = &v["result"];
                    if let Some(cid) = r["conversation_id"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::SessionStarted(cid.to_string()));
                    }
                    if let Some(resp) = r["response"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::FinalFallback(resp.to_string()));
                    }
                    if let Some(u_val) = r.get("usage").or_else(|| v.get("usage")) {
                        if let Some(usage) = parse_usage_object(
                            u_val,
                            &["inputTokens", "input_tokens"],
                            &["outputTokens", "output_tokens"],
                            &["cachedReadTokens", "cache_read_tokens"],
                            &["cachedWriteTokens", "cache_write_tokens"],
                            &["thoughtTokens", "reasoning_tokens"],
                        ) {
                            events.push(ExternalAgentStreamEvent::Usage(usage));
                        }
                    }
                    if let Some(st) = r["status"].as_str() {
                        if !st.eq_ignore_ascii_case("SUCCESS") && !st.is_empty() {
                            let msg = r["error"]
                                .as_str()
                                .unwrap_or("Antigravity execution failed");
                            events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }
        ExternalAgentId::ClaudeCode => {
            if let Some(sid) = v["session_id"].as_str().filter(|s| !s.is_empty()) {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            match v["type"].as_str().unwrap_or("") {
                "system" => {
                    if let Some(m) = v["model"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
                    }
                }
                "assistant" => {
                    if let Some(m) = v.pointer("/message/model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
                    }
                    if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                        for block in blocks {
                            match block["type"].as_str().unwrap_or("") {
                                "thinking" => {
                                    if let Some(t) = block["thinking"].as_str().filter(|s| !s.is_empty()) {
                                        events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                                    }
                                }
                                "text" => {
                                    if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                                        events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    // Per-message `assistant` usage is superseded by the cumulative `result` event;
                    // emit usage only from `result` so turn totals are never double-counted.
                }
                "result" => {
                    if let Some(u_val) = v.get("usage").or_else(|| v.pointer("/message/usage")) {
                        if let Some(usage) = parse_usage_object(
                            u_val,
                            &["input_tokens"],
                            &["output_tokens"],
                            &["cache_read_input_tokens", "cache_read_tokens"],
                            &["cache_creation_input_tokens", "cache_write_tokens"],
                            &["reasoning_tokens"],
                        ) {
                            events.push(ExternalAgentStreamEvent::Usage(usage));
                        }
                    }
                    if v["is_error"].as_bool() == Some(true) {
                        let msg = v["result"].as_str().unwrap_or("Claude Code execution failed");
                        events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                    } else if let Some(res) = v["result"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::FinalFallback(res.to_string()));
                    }
                }
                _ => {}
            }
        }
        ExternalAgentId::Codex => {
            match v["type"].as_str().unwrap_or("") {
                "thread.started" => {
                    if let Some(tid) = v["thread_id"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::SessionStarted(tid.to_string()));
                    }
                }
                "item.completed" => {
                    let item = &v["item"];
                    match item["type"].as_str().unwrap_or("") {
                        "agent_message" => {
                            if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                                events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                            }
                        }
                        "reasoning" => {
                            if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                                events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
                "turn.completed" => {
                    if let Some(u_val) = v.get("usage") {
                        if let Some(usage) = parse_usage_object(
                            u_val,
                            &["input_tokens"],
                            &["output_tokens"],
                            &["cached_input_tokens", "cache_read_tokens"],
                            &["cache_write_tokens"],
                            &["reasoning_output_tokens", "reasoning_tokens"],
                        ) {
                            events.push(ExternalAgentStreamEvent::Usage(usage));
                        }
                    }
                }
                "error" | "turn.failed" => {
                    let msg = v["message"]
                        .as_str()
                        .or_else(|| v.pointer("/error/message").and_then(Value::as_str))
                        .unwrap_or("Codex execution failed");
                    events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                }
                _ => {
                    if let Some(t) = v.pointer("/delta/text").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                    }
                }
            }
        }
        ExternalAgentId::OpenCode => {
            if let Some(sid) = v["sessionID"]
                .as_str()
                .or_else(|| v["session_id"].as_str())
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            let ev_type = v["type"].as_str().unwrap_or("");
            let part_type = v.pointer("/part/type").and_then(Value::as_str).unwrap_or("");
            if ev_type == "error" || part_type == "error" {
                let msg = v
                    .pointer("/error/data/message")
                    .and_then(Value::as_str)
                    .or_else(|| v.pointer("/error/message").and_then(Value::as_str))
                    .or_else(|| v["message"].as_str())
                    .or_else(|| v.pointer("/part/error").and_then(Value::as_str))
                    .or_else(|| v.pointer("/part/text").and_then(Value::as_str))
                    .or_else(|| v["text"].as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("OpenCode execution failed");
                events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
            } else if let Some(t) = v
                .pointer("/part/text")
                .and_then(Value::as_str)
                .or_else(|| v["text"].as_str())
                .or_else(|| v["delta"].as_str())
                .filter(|s| !s.is_empty())
            {
                if ev_type == "reasoning" || part_type == "reasoning" {
                    events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                } else {
                    events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                }
            }
            if matches!(ev_type, "step_finish" | "result")
                || v.pointer("/part/tokens").is_some()
                || v.get("tokens").is_some()
            {
                if let Some(tok) = v.pointer("/part/tokens").or_else(|| v.get("tokens")) {
                    if tok.is_object() {
                        let input_tokens = json_u64_any(tok, &["input", "input_tokens"]);
                        let output_tokens = json_u64_any(tok, &["output", "output_tokens"]);
                        let reasoning_tokens = json_u64_any(tok, &["reasoning", "reasoning_tokens"]);
                        let cache_read_tokens = tok
                            .pointer("/cache/read")
                            .and_then(Value::as_u64)
                            .unwrap_or_else(|| json_u64_any(tok, &["cache_read_tokens"]));
                        let cache_write_tokens = tok
                            .pointer("/cache/write")
                            .and_then(Value::as_u64)
                            .unwrap_or_else(|| json_u64_any(tok, &["cache_write_tokens"]));
                        if input_tokens > 0
                            || output_tokens > 0
                            || reasoning_tokens > 0
                            || cache_read_tokens > 0
                            || cache_write_tokens > 0
                        {
                            events.push(ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
                                input_tokens,
                                output_tokens,
                                cache_read_tokens,
                                cache_write_tokens,
                                reasoning_tokens,
                                usage_reported: true,
                            }));
                        }
                    }
                }
            }
        }
        ExternalAgentId::Dsh => {
            if let Some(sid) = v["sessionId"]
                .as_str()
                .or_else(|| v["session_id"].as_str())
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            match v["type"].as_str().unwrap_or("") {
                "thinking" => {
                    if let Some(t) = v["text"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                    }
                }
                "text" => {
                    if let Some(t) = v["text"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                    }
                }
                "status" => {
                    if v["phase"].as_str() == Some("step_end") {
                        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                            let input_tokens = json_u64_any(u, &["inputTokens", "input_tokens"]);
                            let output_tokens = json_u64_any(u, &["outputTokens", "output_tokens"]);
                            let cache_read_tokens =
                                json_u64_any(u, &["cacheReadTokens", "cache_read_tokens"]);
                            let cache_write_tokens =
                                json_u64_any(u, &["cacheWriteTokens", "cache_write_tokens"]);
                            let reasoning_tokens =
                                json_u64_any(u, &["reasoningTokens", "reasoning_tokens"]);
                            if input_tokens > 0 || output_tokens > 0 {
                                events.push(ExternalAgentStreamEvent::Usage(
                                    nola_types::TokenUsage {
                                        input_tokens,
                                        output_tokens,
                                        cache_read_tokens,
                                        cache_write_tokens,
                                        reasoning_tokens,
                                        usage_reported: true,
                                    },
                                ));
                            }
                        }
                    }
                }
                "final" => {
                    let text = v["text"].as_str().unwrap_or("");
                    if !text.is_empty() {
                        events.push(ExternalAgentStreamEvent::FinalFallback(text.to_string()));
                    } else if let Some(reason) = v["reason"].as_str() {
                        if matches!(reason, "error" | "failed" | "aborted") {
                            events.push(ExternalAgentStreamEvent::Error(format!(
                                "DeepSeek Harness ended with reason: {reason}"
                            )));
                        }
                    }
                }
                "error" => {
                    let msg = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .or_else(|| v["error"].as_str())
                        .or_else(|| v["message"].as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("DeepSeek Harness execution failed");
                    events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                }
                _ => {}
            }
        }
    }
    events
}

pub(crate) fn build_external_agent_args(
    agent: ExternalAgentId,
    prompt: &str,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
) -> Vec<String> {
    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_effort = reasoning_effort
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && !s.eq_ignore_ascii_case("default")
                && !s.eq_ignore_ascii_case("auto")
                && !s.eq_ignore_ascii_case("automatic")
                && !s.eq_ignore_ascii_case("none")
        });
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    let mut args: Vec<String> = Vec::new();
    match agent {
        ExternalAgentId::Codex => {
            args.push("exec".into());
            if clean_session.is_some() {
                args.push("resume".into());
            }
            args.extend(["--json", "--skip-git-repo-check"].map(String::from));
            if let Some(model) = clean_model {
                args.extend(["--model".into(), model.into()]);
            }
            if let Some(effort) = clean_effort {
                args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
            }
            if clean_session.is_some_and(|s| s.starts_with('-')) || prompt.starts_with('-') {
                args.push("--".into());
            }
            args.extend(clean_session.map(String::from));
            args.push(prompt.into());
        }
        ExternalAgentId::ClaudeCode => {
            args.extend(["-p", "--output-format", "stream-json", "--verbose"].map(String::from));
            if let Some(m) = clean_model {
                args.push("--model".into());
                args.push(m.into());
            }
            if let Some(eff) = clean_effort {
                args.push("--effort".into());
                args.push(eff.into());
            }
            if let Some(sid) = clean_session {
                args.push("--resume".into());
                args.push(sid.into());
            }
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
        ExternalAgentId::Antigravity => {
            args.extend(["--output-format", "stream-json"].map(String::from));
            if let Some(m) = clean_model {
                args.push("--model".into());
                args.push(m.into());
            }
            if let Some(eff) = clean_effort {
                args.push("--effort".into());
                args.push(eff.into());
            }
            if let Some(sid) = clean_session {
                args.push("--resume".into());
                args.push(sid.into());
            }
            args.push("-p".into());
            args.push(prompt.into());
        }
        ExternalAgentId::OpenCode => {
            args.extend(["run", "--format", "json"].map(String::from));
            if let Some(m) = clean_model {
                args.push("--model".into());
                args.push(m.into());
            }
            if let Some(eff) = clean_effort {
                args.push("--variant".into());
                args.push(eff.into());
                args.push("--thinking".into());
            }
            if let Some(sid) = clean_session {
                args.push("--session".into());
                args.push(sid.into());
            }
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
        ExternalAgentId::Dsh => {
            args.extend(
                ["--profile", "headless", "--json", "--approval-policy", "never"].map(String::from),
            );
            if let Some(sid) = clean_session {
                args.push("--session-id".into());
                args.push(sid.into());
            }
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
    }
    args
}

pub(crate) fn run_external_agent_turn<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut on_event: F,
) -> Result<ExternalAgentRunResult, String>
where
    F: FnMut(ExternalAgentStreamEvent),
{
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let agent = ExternalAgentId::parse(backend)
        .ok_or_else(|| format!("Unsupported external agent backend: {}", backend.trim()))?;
    let spec = agent.spec();
    let normalized = spec.canonical_id;
    let bin_path = resolve_agent_binary(spec)
        .ok_or_else(|| format!("External agent binary for '{normalized}' not found on PATH"))?;

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let mut cmd = build_windows_safe_command(&bin_path);
    apply_real_user_env(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(build_external_agent_args(
            agent,
            prompt,
            external_model,
            reasoning_effort,
            external_session_id,
        ));

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start {normalized} ({}): {e}", bin_path.display()))?;
    let child_pid = child.id();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture stdout from {normalized}"))?;
    let stderr = child.stderr.take();

    let finished = Arc::new(AtomicBool::new(false));
    let reaped = Arc::new(Mutex::new(false));
    let cancel_watcher = Arc::clone(cancel);
    let finished_watcher = Arc::clone(&finished);
    let reaped_watcher = Arc::clone(&reaped);
    let watcher = std::thread::spawn(move || {
        while !finished_watcher.load(Ordering::Acquire) {
            if cancel_watcher.load(Ordering::Acquire) {
                #[cfg(unix)]
                {
                    let pgid = child_pid as libc::pid_t;
                    if pgid > 0 {
                        {
                            let guard = reaped_watcher
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if *guard {
                                break;
                            }
                            unsafe {
                                libc::kill(-pgid, libc::SIGTERM);
                            }
                        }
                        for _ in 0..10 {
                            if finished_watcher.load(Ordering::Acquire) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        if !finished_watcher.load(Ordering::Acquire) {
                            let guard = reaped_watcher
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if !*guard && !finished_watcher.load(Ordering::Acquire) {
                                unsafe {
                                    libc::kill(-pgid, libc::SIGKILL);
                                }
                            }
                        }
                    }
                }
                #[cfg(windows)]
                {
                    let guard = reaped_watcher
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if !*guard {
                        let mut kill_cmd = std::process::Command::new("taskkill");
                        nola_modules::local_models_plugins::hide_console_window(&mut kill_cmd);
                        let _ = kill_cmd
                            .args(["/T", "/F", "/PID", &child_pid.to_string()])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    }
                }
                #[cfg(not(any(unix, windows)))]
                let _ = (&reaped_watcher, child_pid);
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    });

    let stderr_handle = stderr.map(|err| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let mut r = BufReader::new(err);
            let _ = std::io::Read::read_to_string(&mut r, &mut s);
            s
        })
    });

    struct ExternalChildThreadsGuard {
        finished: Arc<AtomicBool>,
        watcher: Option<std::thread::JoinHandle<()>>,
        stderr_handle: Option<std::thread::JoinHandle<String>>,
    }
    impl Drop for ExternalChildThreadsGuard {
        fn drop(&mut self) {
            self.finished.store(true, Ordering::Release);
            if let Some(h) = self.watcher.take() {
                let _ = h.join();
            }
            if let Some(h) = self.stderr_handle.take() {
                let _ = h.join();
            }
        }
    }
    let mut threads_guard = ExternalChildThreadsGuard {
        finished: Arc::clone(&finished),
        watcher: Some(watcher),
        stderr_handle,
    };

    let mut acc_text = String::new();
    let mut fallback_text: Option<String> = None;
    let mut reported_model: Option<String> = clean_model.map(ToString::to_string);
    let mut session_id: Option<String> = external_session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let mut acc_usage = nola_types::TokenUsage::default();
    let mut stream_error: Option<String> = None;

    let reader = BufReader::new(stdout);
    for line_res in reader.lines() {
        if cancel.load(Ordering::Acquire) {
            #[cfg(unix)]
            {
                let pgid = child_pid as libc::pid_t;
                if pgid > 0 {
                    let guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
                    if !*guard {
                        unsafe {
                            libc::kill(-pgid, libc::SIGTERM);
                        }
                    }
                }
            }
            #[cfg(windows)]
            {
                let guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
                if !*guard {
                    let mut kill_cmd = std::process::Command::new("taskkill");
                    nola_modules::local_models_plugins::hide_console_window(&mut kill_cmd);
                    let _ = kill_cmd
                        .args(["/T", "/F", "/PID", &child_pid.to_string()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
            break;
        }
        let Ok(line) = line_res else { break };
        for ev in parse_external_stream_line(&normalized, &line) {
            match &ev {
                ExternalAgentStreamEvent::TextDelta(t) => acc_text.push_str(t),
                ExternalAgentStreamEvent::ModelReported(m) => {
                    if reported_model.is_none() {
                        reported_model = Some(m.clone());
                    }
                }
                ExternalAgentStreamEvent::SessionStarted(sid) => {
                    session_id = Some(sid.clone());
                }
                ExternalAgentStreamEvent::Usage(u) => {
                    acc_usage.input_tokens = acc_usage.input_tokens.saturating_add(u.input_tokens);
                    acc_usage.output_tokens =
                        acc_usage.output_tokens.saturating_add(u.output_tokens);
                    acc_usage.cache_read_tokens = acc_usage
                        .cache_read_tokens
                        .saturating_add(u.cache_read_tokens);
                    acc_usage.cache_write_tokens = acc_usage
                        .cache_write_tokens
                        .saturating_add(u.cache_write_tokens);
                    acc_usage.reasoning_tokens = acc_usage
                        .reasoning_tokens
                        .saturating_add(u.reasoning_tokens);
                    acc_usage.usage_reported |= u.usage_reported;
                }
                ExternalAgentStreamEvent::FinalFallback(f) => {
                    fallback_text = Some(f.clone());
                }
                ExternalAgentStreamEvent::Error(e) => {
                    stream_error = Some(e.clone());
                }
                ExternalAgentStreamEvent::ReasoningDelta(_) => {}
            }
            on_event(ev);
        }
    }

    let status = loop {
        let waited = {
            let mut reaped_guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
            match child.try_wait() {
                Ok(Some(st)) => {
                    *reaped_guard = true;
                    Ok(Some(st))
                }
                Ok(None) => Ok(None),
                Err(e) => {
                    *reaped_guard = true;
                    Err(e)
                }
            }
        };
        match waited {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("Failed waiting for {normalized}: {e}")),
        }
    };
    finished.store(true, Ordering::Release);
    if let Some(h) = threads_guard.watcher.take() {
        let _ = h.join();
    }
    let stderr_text = threads_guard
        .stderr_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let was_cancelled = cancel.load(Ordering::Acquire);
    let final_text = if !acc_text.trim().is_empty() {
        acc_text
    } else if let Some(fb) = fallback_text {
        if !fb.trim().is_empty() && (stream_error.is_some() || (!was_cancelled && !status.success())) {
            on_event(ExternalAgentStreamEvent::TextDelta(fb.clone()));
        }
        fb
    } else {
        acc_text
    };

    if !was_cancelled {
        if let Some(err) = stream_error {
            return Err(err);
        }
        if !status.success() {
            let detail = stderr_text.trim();
            return Err(if detail.is_empty() {
                format!("{normalized} exited with status {status}")
            } else {
                format!(
                    "{normalized} failed: {}",
                    detail.chars().take(400).collect::<String>()
                )
            });
        }
    }

    Ok(ExternalAgentRunResult {
        final_text,
        reported_model,
        session_id,
        usage: acc_usage,
        cancelled: was_cancelled,
    })
}

/// Build a compact execution-targets discovery snapshot (strictly bounded well below
/// the 24 KiB spill budget) for `list_execution_targets`.
pub fn build_execution_targets_snapshot(store: &nola_store::Store) -> Value {
    let cfg = crate::config::load_active_config(store);
    let (disabled_conns, disabled_models) =
        crate::config::disabled_connections_and_models(store);

    const MAX_NOLA_MODELS: usize = 36;
    const MAX_EXTERNAL_MODELS: usize = 12;

    let mut nola_models: Vec<Value> = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for conn in &cfg.llm.connections {
        if disabled_conns.contains(&conn.id) {
            continue;
        }
        let wire_proto = conn.model_protocol().as_str();
        for entry in &conn.models {
            if nola_models.len() >= MAX_NOLA_MODELS {
                break;
            }
            if disabled_models.contains(&(conn.id.clone(), entry.id.clone())) {
                continue;
            }
            let full_id = format!("{}:{}", conn.id, entry.id);
            if !seen_ids.insert(full_id.clone()) {
                continue;
            }
            let mut caps = conn.model_capabilities(&entry.id, Some(entry), false);
            if let Some(ov) = cfg.capability_override(&conn.id, wire_proto, &entry.id) {
                caps.tool_calls = ov["toolCalls"] == true;
                caps.reasoning = ov["reasoning"] == true;
                caps.image_input = ov["imageInput"] == true;
            }
            let context_window = crate::model_catalog::resolve_model_context_window(
                entry.context_window,
                &conn.endpoint,
                &entry.id,
                false,
            );
            nola_models.push(json!({
                "id": full_id,
                "connection": conn.id,
                "context_window": context_window,
                "tool_calls": caps.tool_calls,
                "reasoning": caps.reasoning,
                "image_input": caps.image_input,
            }));
        }
        if nola_models.len() >= MAX_NOLA_MODELS {
            break;
        }
    }

    if nola_models.len() < MAX_NOLA_MODELS {
        for rt in nola_modules::LocalModelProcessManager::global().list_running_models() {
            if nola_models.len() >= MAX_NOLA_MODELS {
                break;
            }
            let Some(rid) = rt
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let model_name = rt
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(rid);
            let conn_id = format!("local:{rid}");
            let legacy_full_id = format!("{conn_id}:{model_name}");
            if seen_ids.contains(&legacy_full_id) || !seen_ids.insert(conn_id.clone()) {
                continue;
            }
            let caps = crate::model_catalog::infer_model_capabilities(model_name, None);
            let context_window = rt
                .get("context_window")
                .or_else(|| rt.get("contextWindow"))
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or_else(|| {
                    crate::model_catalog::resolve_model_context_window(None, "", model_name, false)
                });
            nola_models.push(json!({
                "id": conn_id,
                "connection": conn_id,
                "model_name": model_name,
                "context_window": context_window,
                "tool_calls": caps.tool_calls,
                "reasoning": caps.reasoning,
                "image_input": caps.image_input,
            }));
        }
    }

    let default_model = cfg
        .llm
        .default_model
        .as_ref()
        .map(|d| format!("{}:{}", d.connection, d.model));

    let external_backends: Vec<Value> = query_usage(None, false)
        .into_iter()
        .map(|entry| {
            let installed = entry
                .get("available")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let usage = entry.get("usage_quota").unwrap_or(&Value::Null);
            let usage_available = usage
                .get("available")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let authenticated = installed && usage_available;
            let limit_reached = usage
                .get("limit_reached")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || usage.get("allowed").and_then(Value::as_bool) == Some(false)
                || usage.get("remaining_percent").and_then(Value::as_u64) == Some(0);
            let quota_status = if !installed {
                "not_installed"
            } else if limit_reached {
                "exhausted"
            } else if usage_available {
                "ok"
            } else if usage.get("error").and_then(Value::as_str).is_some() {
                "unavailable"
            } else {
                "unknown"
            };
            let quota_summary = usage
                .get("summary")
                .and_then(Value::as_str)
                .or_else(|| usage.get("error").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(100).collect::<String>());
            let models: Vec<String> = entry
                .get("models")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            m.get("id")
                                .and_then(Value::as_str)
                                .or_else(|| m.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                        })
                        .take(MAX_EXTERNAL_MODELS)
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "id": entry.get("id").cloned().unwrap_or(Value::Null),
                "name": entry.get("display_name").cloned().unwrap_or(Value::Null),
                "installed": installed,
                "authenticated": authenticated,
                "quota_status": quota_status,
                "quota_summary": quota_summary,
                "default_model": entry.get("default_model_id").cloned().unwrap_or(Value::Null),
                "models": models,
            })
        })
        .collect();

    let experts: Vec<Value> = store
        .list_module_records::<Value>("expert_peer")
        .unwrap_or_default()
        .into_iter()
        .filter(nola_engine::subagents::is_callable_expert_record)
        .filter_map(|v| {
            let id = v.get("id").and_then(Value::as_str)?.trim();
            let name = v.get("name").and_then(Value::as_str)?.trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            let desc = v
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(120).collect::<String>());
            Some(json!({
                "id": id,
                "name": name,
                "execution_backend": nola_engine::expert_executor::read_expert_backend(&v),
                "model_override": nola_engine::subagents::expert_model_override(&v),
                "reasoning_effort": nola_engine::subagents::expert_reasoning_effort(&v),
                "description": desc,
            }))
        })
        .collect();

    json!({
        "tiers": ["inherit", "fast", "balanced", "strong"],
        "nola": {
            "default_model": default_model,
            "default_subagent_model": cfg.llm.default_subagent_model,
            "fast_model": cfg.llm.fast_model,
            "strong_model": cfg.llm.strong_model,
            "models": nola_models,
        },
        "external_backends": external_backends,
        "experts": experts,
    })
}

/// Register the Core external execution backend runner, tier route resolver, and
/// execution-targets provider into `nola-engine`'s `expert_executor` hooks so
/// `spawn_agent`, `delegate_expert`, `list_execution_targets`, and room/peer expert
/// calls use authoritative Core routing and execute external backends directly
/// through `run_external_agent_turn`.
pub(crate) fn ensure_external_expert_runner_registered() {
    use std::sync::{Arc, Once};
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        nola_engine::expert_executor::register_external_runner(Arc::new(
            |req: nola_engine::expert_executor::ExternalExpertTurnRequest,
             on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta)| {
                let mut acc_reasoning = String::new();
                let res = run_external_agent_turn(
                    &req.backend,
                    &req.prompt,
                    &req.workspace,
                    req.model.as_deref(),
                    req.reasoning_effort.as_deref(),
                    None,
                    &req.cancel,
                    |ev| match ev {
                        ExternalAgentStreamEvent::TextDelta(t) => {
                            on_delta(nola_types::ModelStreamDelta::Text(t));
                        }
                        ExternalAgentStreamEvent::ReasoningDelta(r) => {
                            acc_reasoning.push_str(&r);
                            on_delta(nola_types::ModelStreamDelta::Reasoning(r));
                        }
                        _ => {}
                    },
                )?;
                if res.cancelled {
                    return Err("cancelled".into());
                }
                Ok(nola_engine::expert_executor::ExternalExpertTurnResponse {
                    final_text: res.final_text,
                    reasoning: (!acc_reasoning.trim().is_empty()).then_some(acc_reasoning),
                    model: res.reported_model,
                    usage: res.usage,
                })
            },
        ));
        nola_engine::register_tier_route_resolver(Arc::new(
            crate::config::resolve_subagent_tier_route,
        ));
        nola_engine::register_execution_targets_provider(Arc::new(
            build_execution_targets_snapshot,
        ));
    });
}
