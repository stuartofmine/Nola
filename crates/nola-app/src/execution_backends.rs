// SPDX-License-Identifier: AGPL-3.0-only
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

/// External-agent binary/version/model catalog TTL (10 minutes).
const CATALOG_CACHE_TTL: Duration = Duration::from_secs(600);
/// Per-backend usage quota TTL (3 minutes).
const USAGE_CACHE_TTL: Duration = Duration::from_secs(180);
/// Whole-snapshot TTL for `query_usage` responses (3 minutes; avoids repeated CLI/HTTP probes on page mounts).
const QUERY_USAGE_SNAPSHOT_TTL: Duration = Duration::from_secs(180);
/// Antigravity `agy usage` makes upstream quota calls; cache for 10 minutes
/// (matching Magpie's `agyAutoReadEvery`) to avoid excessive polling.
const AGY_USAGE_CACHE_TTL: Duration = Duration::from_secs(600);
/// Minimum `agy` CLI version that ships the read-only `agy usage --json` subcommand.
const AGY_USAGE_CMD_MIN_VERSION: &str = "1.5.22";
const DISK_CATALOG_SCHEMA_VERSION: u64 = 1;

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
    let stamp = binary_stamp(bin)?;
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

#[derive(Clone, Copy, Default)]
pub(crate) struct OpenCodeCliCaps {
    pub standalone: bool,
    pub auto_approve: bool,
}

pub(crate) fn opencode_cli_caps(bin: &Path) -> OpenCodeCliCaps {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, OpenCodeCliCaps>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let probe = || {
        let help = run_command_with_timeout(bin, &["run", "--help"], Duration::from_secs(3))
            .or_else(|| run_command_with_timeout(bin, &["--help"], Duration::from_secs(2)))
            .unwrap_or_default();
        OpenCodeCliCaps {
            standalone: help.split_whitespace().any(|flag| flag == "--standalone"),
            auto_approve: help.split_whitespace().any(|flag| flag == "--auto"),
        }
    };
    if let Some(stamp) = binary_stamp(bin) {
        if let Ok(guard) = cache.lock() {
            if let Some(&caps) = guard.get(&stamp) {
                return caps;
            }
        }
        let caps = probe();
        if let Ok(mut guard) = cache.lock() {
            guard.insert(stamp, caps);
        }
        return caps;
    }
    probe()
}

pub(crate) fn opencode_supports_standalone(bin: &Path) -> bool {
    opencode_cli_caps(bin).standalone
}

pub(crate) fn agy_supports_no_server(bin: &Path) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(stamp) = binary_stamp(bin) {
        if let Ok(guard) = cache.lock() {
            if let Some(&supported) = guard.get(&stamp) {
                return supported;
            }
        }
        let supported = run_command_with_timeout(bin, &["--help"], Duration::from_secs(3))
            .is_some_and(|help| help.split_whitespace().any(|flag| flag == "--no-server"));
        if let Ok(mut guard) = cache.lock() {
            guard.insert(stamp, supported);
        }
        return supported;
    }
    run_command_with_timeout(bin, &["--help"], Duration::from_secs(3))
        .is_some_and(|help| help.split_whitespace().any(|flag| flag == "--no-server"))
}

pub fn backend_supports_mcp_bridge(backend: &str) -> bool {
    ExternalAgentId::parse(backend).is_some()
}

pub(crate) fn resolve_backend_binary(backend: &str) -> Option<PathBuf> {
    let agent = ExternalAgentId::parse(backend)?;
    resolve_agent_binary(agent.spec())
}

fn resolve_agent_binary(spec: &ExternalAgentSpec) -> Option<PathBuf> {
    if let Some(custom) = cached_agent_profile(spec.canonical_id)
        .custom_binary_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(found) = find_binary_on_path(custom) {
            return Some(found);
        }
    }
    spec.binary_env_override
        .and_then(|env_key| std::env::var(env_key).ok())
        .and_then(|p| find_binary_on_path(&p))
        .or_else(|| find_binary_on_path(spec.binary_name))
}

fn external_catalog_cache_path() -> PathBuf {
    if let Some(nola_home) = std::env::var_os("NOLA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(nola_home)
            .join("runtime")
            .join("external_backends_catalog_v2.json");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join(".nola")
            .join("runtime")
            .join("external_backends_catalog_v2.json");
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(profile)
            .join(".nola")
            .join("runtime")
            .join("external_backends_catalog_v2.json");
    }
    let tmp = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    tmp.join("nola")
        .join("runtime")
        .join("external_backends_catalog_v2.json")
}

fn external_catalog_env_fingerprint() -> String {
    let mut parts = Vec::with_capacity(SUPPORTED_EXTERNAL_AGENTS.len() * 2 + 2);
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        if let Some(key) = spec.binary_env_override {
            let val = std::env::var(key).unwrap_or_default();
            parts.push(format!("{key}={val}"));
        }
        let custom_bin = cached_agent_profile(spec.canonical_id)
            .custom_binary_path
            .unwrap_or_default();
        if !custom_bin.is_empty() {
            parts.push(format!("custom_bin:{}={custom_bin}", spec.canonical_id));
        }
    }
    parts.push(format!(
        "CODEX_HOME={}",
        std::env::var("CODEX_HOME").unwrap_or_default()
    ));
    parts.push(format!(
        "NOLA_REAL_HOME={}",
        std::env::var("NOLA_REAL_HOME").unwrap_or_default()
    ));
    parts.join("|")
}

#[derive(Clone)]
struct CachedUnifiedCatalog {
    captured_at: Instant,
    cache_path: PathBuf,
    env_fingerprint: String,
    entries: HashMap<String, Value>,
}

fn unified_catalog_cache() -> &'static Mutex<Option<CachedUnifiedCatalog>> {
    static CACHE: OnceLock<Mutex<Option<CachedUnifiedCatalog>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn catalog_refresh_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn load_disk_catalog_snapshot(
    path: &Path,
    env_fingerprint: &str,
) -> Option<HashMap<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    if parsed.get("schema_version").and_then(Value::as_u64) != Some(DISK_CATALOG_SCHEMA_VERSION) {
        return None;
    }
    if parsed.get("env_fingerprint").and_then(Value::as_str) != Some(env_fingerprint) {
        return None;
    }
    let saved_at_ms = parsed.get("saved_at_ms").and_then(Value::as_i64)?;
    let age_ms = now_ms().saturating_sub(saved_at_ms);
    if age_ms < 0 || age_ms >= CATALOG_CACHE_TTL.as_millis() as i64 {
        return None;
    }
    let obj = parsed.get("entries").and_then(Value::as_object)?;
    let mut entries = HashMap::with_capacity(obj.len());
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        let entry = obj.get(spec.canonical_id)?;
        if !entry.is_object() {
            return None;
        }
        entries.insert(spec.canonical_id.to_string(), entry.clone());
    }
    Some(entries)
}

fn save_disk_catalog_snapshot(
    path: &Path,
    env_fingerprint: &str,
    entries: &HashMap<String, Value>,
) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let payload = json!({
        "schema_version": DISK_CATALOG_SCHEMA_VERSION,
        "saved_at_ms": now_ms(),
        "env_fingerprint": env_fingerprint,
        "entries": entries,
    });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        "external_backends_catalog_v2.{}.{}.tmp",
        std::process::id(),
        seq
    ));
    if std::fs::write(&tmp_path, bytes).is_ok() {
        if std::fs::rename(&tmp_path, path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    }
}

fn get_or_refresh_external_catalog(force_refresh: bool) -> HashMap<String, Value> {
    let cache_path = external_catalog_cache_path();
    let env_fp = external_catalog_env_fingerprint();
    if !force_refresh {
        if let Ok(guard) = unified_catalog_cache().lock() {
            if let Some(cached) = guard.as_ref() {
                if cached.captured_at.elapsed() < CATALOG_CACHE_TTL
                    && cached.cache_path == cache_path
                    && cached.env_fingerprint == env_fp
                {
                    return cached.entries.clone();
                }
            }
        }
    }
    let _refresh_guard = catalog_refresh_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !force_refresh {
        if let Ok(guard) = unified_catalog_cache().lock() {
            if let Some(cached) = guard.as_ref() {
                if cached.captured_at.elapsed() < CATALOG_CACHE_TTL
                    && cached.cache_path == cache_path
                    && cached.env_fingerprint == env_fp
                {
                    return cached.entries.clone();
                }
            }
        }
        if let Some(disk_entries) = load_disk_catalog_snapshot(&cache_path, &env_fp) {
            if let Ok(mut guard) = unified_catalog_cache().lock() {
                *guard = Some(CachedUnifiedCatalog {
                    captured_at: Instant::now(),
                    cache_path,
                    env_fingerprint: env_fp,
                    entries: disk_entries.clone(),
                });
            }
            return disk_entries;
        }
    } else if let Ok(mut vguard) = version_cache().lock() {
        vguard.clear();
    }

    let entries: HashMap<String, Value> = std::thread::scope(|s| {
        let handles: Vec<_> = SUPPORTED_EXTERNAL_AGENTS
            .iter()
            .map(|spec| {
                s.spawn(move || {
                    let bin = resolve_agent_binary(spec);
                    let available = bin.is_some();
                    let (version, catalog) = std::thread::scope(|inner| {
                        let v_handle =
                            inner.spawn(|| bin.as_deref().and_then(probe_binary_version));
                        let catalog = catalog_info_for(spec.id, bin.as_deref(), force_refresh);
                        let version = v_handle.join().ok().flatten();
                        (version, catalog)
                    });
                    (
                        spec.canonical_id.to_string(),
                        json!({
                            "id": spec.canonical_id,
                            "display_name": spec.display_name,
                            "available": available,
                            "version": version,
                            "default_model_id": catalog.default_model_id,
                            "default_reasoning_effort": catalog.default_reasoning_effort,
                            "models": catalog.models,
                        }),
                    )
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });

    save_disk_catalog_snapshot(&cache_path, &env_fp, &entries);
    if let Ok(mut guard) = unified_catalog_cache().lock() {
        *guard = Some(CachedUnifiedCatalog {
            captured_at: Instant::now(),
            cache_path,
            env_fingerprint: env_fp,
            entries: entries.clone(),
        });
    }
    entries
}

/// Persisted KV key storing per-external-provider execution environment policy overrides.
pub const KV_EXTERNAL_PROVIDER_ENV_POLICIES: &str = "external_provider_env_policies";

/// Per-provider execution environment binding managed by Core `RuntimeManager`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ExternalProviderEnvBinding {
    pub policy: nola_tools::ExecutionEnvironmentPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
}

impl Default for ExternalProviderEnvBinding {
    fn default() -> Self {
        Self {
            policy: nola_tools::ExecutionEnvironmentPolicy::UserEnvironment,
            plugin_id: None,
        }
    }
}

fn provider_env_policy_cache() -> &'static std::sync::RwLock<std::collections::BTreeMap<String, ExternalProviderEnvBinding>> {
    static CACHE: OnceLock<std::sync::RwLock<std::collections::BTreeMap<String, ExternalProviderEnvBinding>>> = OnceLock::new();
    CACHE.get_or_init(|| std::sync::RwLock::new(std::collections::BTreeMap::new()))
}

const KV_EXTERNAL_AGENT_PROFILES: &str = "external_agent_profiles_v1";

/// Orca-inspired per-agent runtime override configuration persisted in Rust Core SQLite.
/// Non-secret env vars live in KV; secret keys (`*_KEY`, `*_TOKEN`, `*_SECRET`) live in the
/// encrypted vault and are exposed redacted in read APIs.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ExternalAgentProfileConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_binary_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env_vars: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_env_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_model_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_effort: Option<String>,
}

fn is_secret_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn secret_env_vault_name(backend: &str, env_key: &str) -> String {
    format!("ext_agent_env:{}:{}", backend.trim().to_ascii_lowercase(), env_key.trim())
}

fn agent_profile_cache(
) -> &'static std::sync::RwLock<std::collections::BTreeMap<String, (ExternalAgentProfileConfig, std::collections::BTreeMap<String, String>)>>
{
    static CACHE: OnceLock<
        std::sync::RwLock<
            std::collections::BTreeMap<String, (ExternalAgentProfileConfig, std::collections::BTreeMap<String, String>)>,
        >,
    > = OnceLock::new();
    CACHE.get_or_init(|| std::sync::RwLock::new(std::collections::BTreeMap::new()))
}

pub fn hydrate_external_agent_profiles(store: &nola_store::Store) {
    let mut map = std::collections::BTreeMap::new();
    let vault = crate::config::open_vault_for_store(store).ok();
    if let Ok(Some(saved)) = store.get_kv(KV_EXTERNAL_AGENT_PROFILES) {
        if let Some(obj) = saved.as_object() {
            for (k, v) in obj {
                if let Ok(cfg) = serde_json::from_value::<ExternalAgentProfileConfig>(v.clone()) {
                    let key = k.trim().to_ascii_lowercase();
                    let mut secrets = std::collections::BTreeMap::new();
                    if let Some(ref vlt) = vault {
                        for sk in &cfg.secret_env_keys {
                            if let Ok(Some(val)) = vlt.get_secret(&secret_env_vault_name(&key, sk)) {
                                if !val.trim().is_empty() {
                                    secrets.insert(sk.clone(), val);
                                }
                            }
                        }
                    }
                    map.insert(key, (cfg, secrets));
                }
            }
        }
    }
    if let Ok(mut guard) = agent_profile_cache().write() {
        *guard = map;
    }
}

pub fn cached_agent_profile(backend: &str) -> ExternalAgentProfileConfig {
    let key = backend.trim().to_ascii_lowercase();
    agent_profile_cache()
        .read()
        .ok()
        .and_then(|g| g.get(&key).map(|(c, _)| c.clone()))
        .unwrap_or_default()
}

pub(crate) fn cached_agent_resolved_env(backend: &str) -> std::collections::BTreeMap<String, String> {
    let key = backend.trim().to_ascii_lowercase();
    let mut out = std::collections::BTreeMap::new();
    if let Ok(guard) = agent_profile_cache().read() {
        if let Some((cfg, secrets)) = guard.get(&key) {
            out.extend(cfg.env_vars.clone());
            out.extend(secrets.clone());
        }
    }
    out
}

pub fn get_external_agent_profile_json(store: &nola_store::Store, backend_id: &str) -> Result<Value, String> {
    let agent = ExternalAgentId::parse(backend_id)
        .ok_or_else(|| format!("Unsupported external agent backend: {}", backend_id.trim()))?;
    let key = agent.as_str();
    hydrate_external_agent_profiles(store);
    let cfg = cached_agent_profile(key);
    let env_binding = cached_provider_env_binding(key);
    Ok(json!({
        "id": key,
        "custom_binary_path": cfg.custom_binary_path,
        "extra_args": cfg.extra_args,
        "env_vars": cfg.env_vars,
        "secret_env_keys": cfg.secret_env_keys,
        "default_model_id": cfg.default_model_id,
        "enabled_model_ids": cfg.enabled_model_ids,
        "default_reasoning_effort": cfg.default_reasoning_effort,
        "environment_policy": env_binding.policy.as_str(),
        "environment_plugin_id": env_binding.plugin_id,
    }))
}

pub fn set_external_agent_profile(
    store: &nola_store::Store,
    backend_id: &str,
    patch: &Value,
) -> Result<Value, String> {
    let agent = ExternalAgentId::parse(backend_id)
        .ok_or_else(|| format!("Unsupported external agent backend: {}", backend_id.trim()))?;
    let key = agent.as_str();
    let text = |value: &Value| value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
    let list = |field: &str| patch.get(field).and_then(Value::as_array)
        .map(|items| items.iter().filter_map(text).collect::<Vec<_>>());

    // Secrets live in the vault, which cannot be opened inside the write below.
    let mut plain = None;
    let mut added_secrets = Vec::new();
    let mut removed_secrets = list("remove_secret_env_keys").unwrap_or_default();
    if let Some(env) = patch.get("env_vars").and_then(Value::as_object) {
        let vault = crate::config::open_vault_for_store(store)?;
        let mut next = std::collections::BTreeMap::new();
        for (name, value) in env {
            let name = name.trim();
            if name.is_empty() || name.contains('=') || name.contains('\0') { continue; }
            let Some(value) = value.as_str().map(str::trim) else { continue };
            match (is_secret_env_key(name), value.is_empty()) {
                (true, true) => removed_secrets.push(name.to_string()),
                (true, false) => {
                    vault.set_secret(&secret_env_vault_name(key, name), value)
                        .map_err(|e| format!("failed to store secret env '{name}': {e}"))?;
                    added_secrets.push(name.to_string());
                }
                (false, true) => {}
                (false, false) => { next.insert(name.to_string(), value.to_string()); }
            }
        }
        plain = Some(next);
    }
    if !removed_secrets.is_empty() {
        if let Ok(vault) = crate::config::open_vault_for_store(store) {
            for name in &removed_secrets { let _ = vault.delete_secret(&secret_env_vault_name(key, name)); }
        }
    }
    if let Some(policy) = patch.get("environment_policy").and_then(text) {
        let policy = nola_tools::ExecutionEnvironmentPolicy::parse_strict(&policy)?;
        let plugin_id = patch.get("environment_plugin_id").and_then(Value::as_str).map(ToString::to_string);
        let _ = set_external_provider_env_policy(store, key, policy, plugin_id)?;
    }

    // Read and write in one transaction: two quick edits must both survive.
    store.with_write_tx(|tx| {
        let mut all: serde_json::Map<String, Value> = tx.get_kv(KV_EXTERNAL_AGENT_PROFILES)?
            .and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let mut cfg: ExternalAgentProfileConfig = all.get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        if let Some(path) = patch.get("custom_binary_path") { cfg.custom_binary_path = text(path); }
        if let Some(args) = list("extra_args") { cfg.extra_args = args; }
        if let Some(env) = plain { cfg.env_vars = env; }
        cfg.secret_env_keys.retain(|name| !removed_secrets.contains(name));
        for name in added_secrets {
            if !cfg.secret_env_keys.contains(&name) { cfg.secret_env_keys.push(name); }
        }
        cfg.patch_models(patch);
        all.insert(key.to_string(), serde_json::to_value(&cfg)?);
        tx.set_kv(KV_EXTERNAL_AGENT_PROFILES, &Value::Object(all))
    }).map_err(|e| format!("failed to persist agent profile: {e}"))?;
    // A new binary, argument or variable can change what the agent offers.
    // Choosing among its models cannot, so that keeps the last discovery.
    if ["custom_binary_path", "extra_args", "env_vars", "remove_secret_env_keys", "environment_policy"]
        .iter().any(|field| patch.get(field).is_some())
    {
        if let Ok(mut guard) = unified_catalog_cache().lock() { *guard = None; }
        let _ = std::fs::remove_file(external_catalog_cache_path());
        if let Ok(mut guard) = query_usage_snapshot_cache().lock() { guard.clear(); }
    }
    get_external_agent_profile_json(store, key)
}

impl ExternalAgentProfileConfig {
    /// The default is always one of the enabled models. An empty list means
    /// the person has not narrowed the models of this agent.
    fn patch_models(&mut self, patch: &Value) {
        let text = |value: &Value| value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
        let enabled = patch.get("enabled_model_ids").and_then(Value::as_array);
        if let Some(items) = enabled {
            self.enabled_model_ids.clear();
            for id in items.iter().filter_map(text) {
                if !self.enabled_model_ids.contains(&id) { self.enabled_model_ids.push(id); }
            }
        }
        if let Some(chosen) = patch.get("default_model_id") {
            self.default_model_id = text(chosen);
            if let Some(id) = self.default_model_id.clone() {
                if !self.enabled_model_ids.contains(&id) { self.enabled_model_ids.push(id); }
            }
        } else if enabled.is_some() && !self.default_model_id.as_ref().is_some_and(|id| self.enabled_model_ids.contains(id)) {
            self.default_model_id = self.enabled_model_ids.first().cloned();
        }
        if let Some(effort) = patch.get("default_reasoning_effort") { self.default_reasoning_effort = text(effort); }
    }
}

/// The model of a turn that names none: the default chosen for this agent.
/// `None` leaves the choice to the agent's own configuration.
pub(crate) fn turn_model(backend: &str, requested: Option<&str>) -> Option<String> {
    requested.map(str::trim).filter(|id| !id.is_empty()).map(ToString::to_string).or_else(|| {
        ExternalAgentId::parse(backend).and_then(|agent| cached_agent_profile(agent.as_str()).default_model_id)
    })
}

/// Model choices of every agent the person has configured.
pub(crate) fn external_agent_defaults(store: &nola_store::Store) -> Value {
    hydrate_external_agent_profiles(store);
    Value::Object(SUPPORTED_EXTERNAL_AGENTS.iter().filter_map(|spec| {
        let profile = cached_agent_profile(spec.canonical_id);
        let chosen = profile.default_model_id.is_some() || !profile.enabled_model_ids.is_empty()
            || profile.default_reasoning_effort.is_some();
        chosen.then(|| (spec.canonical_id.to_string(), json!({
            "default_model_id": profile.default_model_id,
            "enabled_model_ids": profile.enabled_model_ids,
            "default_reasoning_effort": profile.default_reasoning_effort,
        })))
    }).collect())
}

pub fn hydrate_external_provider_env_policies(store: &nola_store::Store) {
    let map = list_external_provider_env_policies(store);
    if let Ok(mut guard) = provider_env_policy_cache().write() {
        *guard = map;
    }
    hydrate_external_agent_profiles(store);
}

pub fn list_external_provider_env_policies(
    store: &nola_store::Store,
) -> std::collections::BTreeMap<String, ExternalProviderEnvBinding> {
    let mut out = std::collections::BTreeMap::new();
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        out.insert(spec.canonical_id.to_string(), ExternalProviderEnvBinding::default());
    }
    if let Ok(Some(saved)) = store.get_kv(KV_EXTERNAL_PROVIDER_ENV_POLICIES) {
        if let Some(obj) = saved.as_object() {
            for (k, v) in obj {
                if let Ok(binding) = serde_json::from_value::<ExternalProviderEnvBinding>(v.clone()) {
                    out.insert(k.trim().to_ascii_lowercase(), binding);
                }
            }
        }
    }
    out
}

pub fn cached_provider_env_binding(backend: &str) -> ExternalProviderEnvBinding {
    let key = backend.trim().to_ascii_lowercase();
    provider_env_policy_cache()
        .read()
        .ok()
        .and_then(|g| g.get(&key).cloned())
        .unwrap_or_default()
}

pub fn set_external_provider_env_policy(
    store: &nola_store::Store,
    provider_id: &str,
    policy: nola_tools::ExecutionEnvironmentPolicy,
    plugin_id: Option<String>,
) -> Result<ExternalProviderEnvBinding, String> {
    let key = provider_id.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err("provider_id cannot be empty".into());
    }
    let clean_plugin_id = match policy {
        nola_tools::ExecutionEnvironmentPolicy::PluginDedicated => {
            let pid = plugin_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "plugin_dedicated policy requires a non-empty plugin_id".to_string())?;
            let sanitized = nola_tools::RuntimeManager::sanitize_scope_id(pid)?;
            let _ = nola_tools::RuntimeManager::ensure_plugin_environment(&sanitized, None)?;
            Some(sanitized)
        }
        _ => None,
    };
    let binding = ExternalProviderEnvBinding { policy, plugin_id: clean_plugin_id };
    let mut all = list_external_provider_env_policies(store);
    all.insert(key.clone(), binding.clone());
    let serialized = serde_json::to_value(&all).map_err(|e| format!("failed to serialize env policies: {e}"))?;
    store
        .set_kv(KV_EXTERNAL_PROVIDER_ENV_POLICIES, &serialized)
        .map_err(|e| format!("failed to persist external provider env policy: {e}"))?;
    if let Ok(mut guard) = provider_env_policy_cache().write() {
        *guard = all;
    }
    Ok(binding)
}

/// Annotate external execution backends with the store's `external_agents` security domain policy
/// so every client (Web, macOS, iOS, Android) gates denied external agents pre-flight before
/// the user authors a prompt.
pub(crate) fn apply_external_agents_policy(
    store: &nola_store::Store,
    mut items: Vec<Value>,
) -> Vec<Value> {
    let cfg = crate::config::load_active_config(store);
    let denied = crate::security_policy::load_security_policy(store, &cfg)
        .tool_policy
        .domain_policies
        .external_agents
        == crate::security_policy::ToolDomainDecision::Deny;
    for item in &mut items {
        let Some(obj) = item.as_object_mut() else { continue };
        let is_nola = obj
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id == "nola");
        if is_nola {
            obj.insert("policy_denied".into(), json!(false));
            continue;
        }
        obj.insert("policy_denied".into(), json!(denied));
        if denied {
            obj.insert("available".into(), json!(false));
            obj.insert("availability".into(), json!("policy_denied"));
            obj.insert(
                "diagnostic".into(),
                json!("External agent execution is disabled by security policy."),
            );
        }
    }
    items
}

/// Canonical execution-backend catalog owned by Rust Core (`nola_types::SUPPORTED_EXTERNAL_AGENTS`)
/// so all 5 platforms render identical runtime choices without hardcoding backend lists.
pub fn execution_backend_catalog() -> Vec<Value> {
    let catalog = get_or_refresh_external_catalog(false);
    let mut out = Vec::with_capacity(1 + SUPPORTED_EXTERNAL_AGENTS.len());
    out.push(json!({
        "id": "nola",
        "display_name": "Nola",
        "kind": "builtin",
        "installed": true,
        "environment_policy": nola_tools::ExecutionEnvironmentPolicy::IsolatedAgent.as_str()
    }));
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        let installed = catalog
            .get(spec.canonical_id)
            .and_then(|e| e.get("available"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let env_binding = cached_provider_env_binding(spec.canonical_id);
        out.push(json!({
            "id": spec.canonical_id,
            "display_name": spec.display_name,
            "kind": "external_cli",
            "installed": installed,
            "environment_policy": env_binding.policy.as_str(),
            "environment_plugin_id": env_binding.plugin_id
        }));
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
    nola_tools::RuntimeManager::real_user_home()
}

fn apply_real_user_env(cmd: &mut std::process::Command) {
    let _ = nola_tools::RuntimeManager::apply_to_command(
        cmd,
        &nola_tools::RuntimeEnvironmentSpec::user_environment(),
    );
}

fn apply_provider_execution_env(backend: &str, cmd: &mut std::process::Command) {
    let binding = cached_provider_env_binding(backend);
    let spec = match binding.policy {
        nola_tools::ExecutionEnvironmentPolicy::UserEnvironment => {
            nola_tools::RuntimeEnvironmentSpec::user_environment()
        }
        nola_tools::ExecutionEnvironmentPolicy::IsolatedAgent => {
            nola_tools::RuntimeEnvironmentSpec::isolated_agent(Some(&format!("provider-{backend}")))
        }
        nola_tools::ExecutionEnvironmentPolicy::PluginDedicated => {
            let pid = binding.plugin_id.as_deref().unwrap_or(backend);
            nola_tools::RuntimeEnvironmentSpec::plugin_dedicated(pid, None)
        }
    };
    if nola_tools::RuntimeManager::apply_to_command(cmd, &spec).is_err() {
        apply_real_user_env(cmd);
    }
    for (k, v) in cached_agent_resolved_env(backend) {
        cmd.env(k, v);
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

fn make_external_model_entry(
    id: &str,
    display_name: &str,
    is_default: bool,
    efforts: &[&str],
    default_effort: Option<&str>,
    context_window: Option<u64>,
) -> Value {
    json!({
        "id": id,
        "display_name": if display_name.trim().is_empty() { id } else { display_name },
        "is_default": is_default,
        "supports_reasoning": !efforts.is_empty(),
        "reasoning_efforts": efforts,
        "default_reasoning_effort": default_effort,
        "context_window": context_window
    })
}

fn agy_models_cache() -> &'static Mutex<Option<(Instant, Vec<Value>, Option<String>)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>, Option<String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn unquote_toml_rhs(rhs: &str) -> &str {
    let val = rhs.split('#').next().unwrap_or("").trim();
    val.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(val)
        .trim()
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
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if lhs.trim() == key {
                let unquoted = unquote_toml_rhs(rhs);
                if !unquoted.is_empty() {
                    return Some(unquoted.to_string());
                }
            }
        }
    }
    None
}

fn codex_catalog_info() -> ExternalCatalogInfo {
    let config_raw = codex_home().and_then(|p| std::fs::read_to_string(p.join("config.toml")).ok());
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

    let mut custom_models: Vec<String> = default_model_id.iter().cloned().collect();
    if let Some(ref raw) = config_raw {
        let mut in_profiles = false;
        for line in raw.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if line.starts_with('[') {
                in_profiles = line.starts_with("[profiles.");
            } else if in_profiles {
                if let Some((lhs, rhs)) = line.split_once('=') {
                    let unquoted = unquote_toml_rhs(rhs);
                    if lhs.trim() == "model"
                        && !unquoted.is_empty()
                        && !custom_models.iter().any(|x| x == unquoted)
                    {
                        custom_models.push(unquoted.to_string());
                    }
                }
            }
        }
    }

    let codex_efforts = ["low", "medium", "high"];
    let fallback_effort = default_reasoning_effort.as_deref().unwrap_or("medium");
    let cache = codex_home()
        .and_then(|p| std::fs::File::open(p.join("models_cache.json")).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok());
    let mut models: Vec<Value> = if custom_provider.is_some() && !custom_models.is_empty() {
        custom_models
            .iter()
            .map(|id| {
                make_external_model_entry(
                    id,
                    id,
                    default_model_id.as_deref() == Some(id.as_str()),
                    &codex_efforts,
                    Some(fallback_effort),
                    None,
                )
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
                let efforts: Vec<&str> = v["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        item.as_str()
                            .or_else(|| item["effort"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                    .collect();
                let model_default_effort = v["default_reasoning_level"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                Some(make_external_model_entry(
                    id,
                    v["display_name"].as_str().unwrap_or(id),
                    default_model_id.as_deref() == Some(id),
                    &efforts,
                    model_default_effort,
                    v["context_window"].as_u64(),
                ))
            })
            .collect()
    };
    if custom_provider.is_none() {
        for id in custom_models {
            if !models.iter().any(|m| m["id"].as_str() == Some(id.as_str())) {
                models.insert(
                    0,
                    make_external_model_entry(
                        &id,
                        &id,
                        default_model_id.as_deref() == Some(id.as_str()),
                        &codex_efforts,
                        Some(fallback_effort),
                        None,
                    ),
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
    let read_ptr = |ptr: &str| -> Option<String> {
        [local_settings.as_ref(), settings.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|v| v.pointer(ptr).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    let get_str = |key: &str| read_ptr(&format!("/{key}"));
    let get_env = |key: &str| read_ptr(&format!("/env/{key}"));

    let custom_base_url = get_env("ANTHROPIC_BASE_URL")
        .filter(|u| !u.to_ascii_lowercase().contains("api.anthropic.com"));
    let default_model_id = get_str("model")
        .or_else(|| get_env("ANTHROPIC_MODEL"))
        .or_else(|| get_env("ANTHROPIC_DEFAULT_SONNET_MODEL"));
    let default_reasoning_effort = get_str("effortLevel").or_else(|| get_str("effort"));
    let efforts = ["low", "medium", "high", "xhigh", "max"];
    let def_eff = |fallback: &'static str| default_reasoning_effort.as_deref().unwrap_or(fallback);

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
        custom_models
            .into_iter()
            .map(|id| {
                make_external_model_entry(
                    &id,
                    &id,
                    default_model_id.as_deref() == Some(id.as_str()),
                    &efforts,
                    Some(def_eff("medium")),
                    None,
                )
            })
            .collect()
    } else {
        let mut list: Vec<Value> = [
            ("opus", "Claude Opus", "medium"),
            ("sonnet", "Claude Sonnet", "medium"),
            ("haiku", "Claude Haiku", "low"),
        ]
        .into_iter()
        .map(|(id, name, fb)| {
            make_external_model_entry(
                id,
                name,
                default_model_id.as_deref() == Some(id),
                &efforts,
                Some(def_eff(fb)),
                None,
            )
        })
        .collect();
        for custom in custom_models.into_iter().rev() {
            if !["opus", "sonnet", "haiku"].contains(&custom.as_str()) {
                list.insert(
                    0,
                    make_external_model_entry(
                        &custom,
                        &custom,
                        default_model_id.as_deref() == Some(custom.as_str()),
                        &efforts,
                        Some(def_eff("medium")),
                        None,
                    ),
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

fn antigravity_catalog_info(bin: Option<&Path>, force_refresh: bool) -> ExternalCatalogInfo {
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
    let cached = (!force_refresh).then(|| {
        agy_models_cache().lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .filter(|(ts, _, _)| ts.elapsed() < CATALOG_CACHE_TTL)
                .map(|(_, models, cur)| (models.clone(), cur.clone()))
        })
    }).flatten();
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
                make_external_model_entry(
                    &m.model_id,
                    &m.display_name,
                    is_def,
                    &efforts,
                    Some(default_reasoning_effort.as_deref().unwrap_or("medium")),
                    None,
                )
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

fn opencode_models_cache() -> &'static Mutex<HashMap<BinaryStamp, (Instant, Vec<String>)>> {
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, (Instant, Vec<String>)>>> = OnceLock::new();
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

fn probe_opencode_models(bin: &Path, force_refresh: bool) -> Vec<String> {
    if let Some(stamp) = binary_stamp(bin) {
        if !force_refresh {
            if let Ok(guard) = opencode_models_cache().lock() {
                if let Some((captured_at, cached)) = guard.get(&stamp) {
                    if captured_at.elapsed() < CATALOG_CACHE_TTL {
                        return cached.clone();
                    }
                }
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
            guard.insert(stamp, (Instant::now(), probed.clone()));
        }
        return probed;
    }
    Vec::new()
}

fn is_opencode_aggregator_provider(prov: &str) -> bool {
    matches!(
        prov.to_ascii_lowercase().as_str(),
        "openrouter"
            | "vercel"
            | "together"
            | "togetherai"
            | "fireworks"
            | "replicate"
            | "huggingface"
            | "litellm"
            | "cloudflare-ai-gateway"
            | "azure-cognitive-services"
            | "amazon-bedrock"
            | "bedrock"
    )
}

fn is_opencode_utility_or_snapshot_model(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    let utility_markers = [
        "embedding",
        "embed-",
        "whisper",
        "tts",
        "dall-e",
        "imagen",
        "transcribe",
        "moderation",
        "realtime",
        "audio",
        "speech",
        "robotics",
        "search-api",
        "deep-research",
        "customtools",
        "codex-mini",
    ];
    if utility_markers.iter().any(|m| lower.contains(m)) {
        return true;
    }
    // Skip dated snapshot variants like `foo-2025-04-14` or `foo-04-2026`
    lower.contains("-2024-")
        || lower.contains("-2025-")
        || lower.contains("-2026-")
        || lower.ends_with("-2024")
        || lower.ends_with("-2025")
        || lower.ends_with("-2026")
}

fn opencode_catalog_info(bin: Option<&Path>, force_refresh: bool) -> ExternalCatalogInfo {
    let home = home_dir();
    let cfg = home.as_ref().and_then(|h| {
        for rel in [".config/opencode/opencode.json", ".config/opencode/opencode.jsonc"] {
            if let Ok(raw) = std::fs::read_to_string(h.join(rel)) {
                if let Ok(v) = serde_json::from_str::<Value>(&strip_jsonc_comments(&raw)) {
                    return Some(v);
                }
            }
        }
        None
    });
    let state_model = home.as_ref().and_then(|h| {
        let raw = std::fs::read_to_string(h.join(".local/state/opencode/model.json")).ok()?;
        serde_json::from_str::<Value>(&raw).ok()
    });
    let variant_map = state_model
        .as_ref()
        .and_then(|v| v.get("variant"))
        .and_then(Value::as_object);

    let mut default_model_id = cfg
        .as_ref()
        .and_then(|v| v["model"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    // Collect user's favorite & recent models from ~/.local/state/opencode/model.json
    let mut state_pinned_ids: Vec<String> = Vec::new();
    if let Some(sm) = state_model.as_ref() {
        for key in ["favorite", "recent"] {
            if let Some(arr) = sm.get(key).and_then(Value::as_array) {
                for item in arr {
                    let prov = item.get("providerID").and_then(Value::as_str).map(str::trim).unwrap_or("");
                    let mid = item.get("modelID").and_then(Value::as_str).map(str::trim).unwrap_or("");
                    if !prov.is_empty() && !mid.is_empty() {
                        let full = format!("{prov}/{mid}");
                        if default_model_id.is_none() && key == "recent" {
                            default_model_id = Some(full.clone());
                        }
                        state_pinned_ids.push(full);
                    }
                }
            }
        }
    }

    let efforts = ["minimal", "low", "medium", "high", "max"];
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    let variant_for = |full_id: &str| -> Option<&str> {
        variant_map
            .and_then(|m| m.get(full_id))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    };

    // 1. Explicitly configured models in opencode.json[c]
    if let Some(providers) = cfg.as_ref().and_then(|c| c.get("provider")).and_then(Value::as_object) {
        for (prov_id, prov_val) in providers {
            if let Some(prov_models) = prov_val.get("models").and_then(Value::as_object) {
                for (model_id, model_val) in prov_models {
                    let full_id = format!("{prov_id}/{model_id}");
                    if !seen.insert(full_id.clone()) {
                        continue;
                    }
                    models.push(make_external_model_entry(
                        &full_id,
                        model_val.get("name").and_then(Value::as_str).unwrap_or(model_id),
                        default_model_id.as_deref() == Some(full_id.as_str()),
                        &efforts,
                        variant_for(&full_id),
                        model_val.pointer("/limit/context").and_then(Value::as_u64),
                    ));
                }
            }
        }
    }

    // 2. Favorite & recent models from ~/.local/state/opencode/model.json
    for full_id in state_pinned_ids {
        if !seen.insert(full_id.clone()) {
            continue;
        }
        let display = full_id.split('/').nth(1).unwrap_or(&full_id);
        models.push(make_external_model_entry(
            &full_id,
            display,
            default_model_id.as_deref() == Some(full_id.as_str()),
            &efforts,
            variant_for(&full_id),
            None,
        ));
    }

    // 3. Curated models from `opencode models` (exclude bulk aggregator floods like OpenRouter's 300+ catalog,
    //    filter non-chat/dated snapshot noise, and cap per-provider & total count so the picker stays usable).
    const MAX_PROBED_PER_PROVIDER: usize = 6;
    const MAX_TOTAL_OPENCODE_MODELS: usize = 24;
    if let Some(bin_path) = bin {
        let mut per_provider_count: HashMap<String, usize> = HashMap::new();
        for full_id in probe_opencode_models(bin_path, force_refresh) {
            if models.len() >= MAX_TOTAL_OPENCODE_MODELS {
                break;
            }
            let Some((prov, model_part)) = full_id.split_once('/') else {
                continue;
            };
            if is_opencode_aggregator_provider(prov)
                || is_opencode_utility_or_snapshot_model(model_part)
            {
                continue;
            }
            let count = per_provider_count.entry(prov.to_string()).or_insert(0);
            if *count >= MAX_PROBED_PER_PROVIDER || !seen.insert(full_id.clone()) {
                continue;
            }
            *count += 1;
            models.push(make_external_model_entry(
                &full_id,
                model_part,
                default_model_id.as_deref() == Some(full_id.as_str()),
                &efforts,
                variant_for(&full_id),
                None,
            ));
        }
    }
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort: None,
    }
}

fn dsh_models_cache(
) -> &'static Mutex<HashMap<BinaryStamp, (Instant, Option<String>, Vec<(String, String)>)>> {
    static CACHE: OnceLock<
        Mutex<HashMap<BinaryStamp, (Instant, Option<String>, Vec<(String, String)>)>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dsh_catalog_info(bin: Option<&Path>, force_refresh: bool) -> ExternalCatalogInfo {
    let mut default_model_id: Option<String> = None;
    let mut discovered: Vec<(String, String)> = Vec::new();
    if let Some(bin_path) = bin {
        if let Some(stamp) = binary_stamp(bin_path) {
            let cached = if force_refresh {
                None
            } else {
                dsh_models_cache().lock().ok().and_then(|g| {
                    g.get(&stamp).and_then(|(captured_at, def, list)| {
                        (captured_at.elapsed() < CATALOG_CACHE_TTL)
                            .then(|| (def.clone(), list.clone()))
                    })
                })
            };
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
                    guard.insert(
                        stamp,
                        (Instant::now(), default_model_id.clone(), discovered.clone()),
                    );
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
            make_external_model_entry(
                &id,
                &display,
                resolved_default.as_deref() == Some(id.as_str()),
                &efforts,
                None,
                None,
            )
        })
        .collect();
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id: resolved_default,
        default_reasoning_effort: None,
    }
}

fn curated_external_catalog(
    configured_default: Option<String>,
    curated: &[(&str, &str, Option<u64>)],
) -> ExternalCatalogInfo {
    let default_id = configured_default
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| curated.first().map(|(id, _, _)| (*id).to_string()));
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(ref d) = default_id {
        if !curated.iter().any(|(id, _, _)| id == d) {
            seen.insert(d.clone());
            models.push(make_external_model_entry(d, d, true, &[], None, None));
        }
    }
    for (id, label, ctx) in curated {
        if seen.insert((*id).to_string()) {
            let is_def = default_id.as_deref() == Some(*id);
            models.push(make_external_model_entry(id, label, is_def, &[], None, *ctx));
        }
    }
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id: default_id,
        default_reasoning_effort: None,
    }
}

fn read_json_string_field(rel_path: &str, keys: &[&str]) -> Option<String> {
    let raw = home_dir().and_then(|h| std::fs::read_to_string(h.join(rel_path)).ok())?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    for k in keys {
        if let Some(s) = val.pointer(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    None
}

fn read_kv_line_field(rel_path: &str, prefixes: &[&str]) -> Option<String> {
    let raw = home_dir().and_then(|h| std::fs::read_to_string(h.join(rel_path)).ok())?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        for prefix in prefixes {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let rhs = rest.trim_start_matches([' ', '=', ':']).trim();
                let val = unquote_toml_rhs(rhs);
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn cursor_agent_catalog_info() -> ExternalCatalogInfo {
    let def = read_json_string_field(".cursor/cli-config.json", &["/model/modelId", "/model"]);
    curated_external_catalog(
        def,
        &[
            ("auto", "Auto", None),
            ("claude-sonnet-4-6", "Claude Sonnet 4.6", Some(200_000)),
            ("gpt-5.4", "GPT-5.4", Some(400_000)),
            ("gemini-2.5-pro", "Gemini 2.5 Pro", Some(1_000_000)),
        ],
    )
}

fn kimi_code_catalog_info() -> ExternalCatalogInfo {
    let def = read_kv_line_field(".kimi/config.toml", &["default_model", "model"])
        .or_else(|| read_kv_line_field(".kimi-code/config.toml", &["default_model", "model"]));
    curated_external_catalog(
        def,
        &[
            ("kimi-for-coding", "Kimi for Coding", Some(262_144)),
            ("kimi-k2.5", "Kimi K2.5", Some(262_144)),
        ],
    )
}

fn qwen_code_catalog_info() -> ExternalCatalogInfo {
    let def = read_json_string_field(".qwen/settings.json", &["/model/name", "/model"]);
    curated_external_catalog(
        def,
        &[
            ("qwen3-coder-plus", "Qwen3 Coder Plus", Some(262_144)),
            ("qwen-max", "Qwen Max", Some(131_072)),
        ],
    )
}

fn copilot_cli_catalog_info() -> ExternalCatalogInfo {
    let def = read_json_string_field(".copilot/config.json", &["/model"]);
    curated_external_catalog(
        def,
        &[
            ("claude-sonnet-4.5", "Claude Sonnet 4.5", Some(200_000)),
            ("gpt-5.4", "GPT-5.4", Some(400_000)),
            ("gemini-2.5-pro", "Gemini 2.5 Pro", Some(1_000_000)),
        ],
    )
}

fn goose_catalog_info() -> ExternalCatalogInfo {
    let def = read_kv_line_field(".config/goose/config.yaml", &["GOOSE_MODEL"]);
    curated_external_catalog(
        def,
        &[
            ("claude-sonnet-4-6", "Claude Sonnet 4.6", Some(200_000)),
            ("gpt-5.4", "GPT-5.4", Some(400_000)),
        ],
    )
}

fn catalog_info_for(
    agent: ExternalAgentId,
    bin: Option<&Path>,
    force_refresh: bool,
) -> ExternalCatalogInfo {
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
        ExternalAgentId::Antigravity => antigravity_catalog_info(bin, force_refresh),
        ExternalAgentId::OpenCode => opencode_catalog_info(bin, force_refresh),
        ExternalAgentId::Dsh => dsh_catalog_info(bin, force_refresh),
        ExternalAgentId::CursorAgent => cursor_agent_catalog_info(),
        ExternalAgentId::KimiCode => kimi_code_catalog_info(),
        ExternalAgentId::QwenCode => qwen_code_catalog_info(),
        ExternalAgentId::CopilotCli => copilot_cli_catalog_info(),
        ExternalAgentId::Goose => goose_catalog_info(),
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
    // The window that is used up decides how long the limit lasts.
    let used_up = |window: &Value| window["used_percent"].as_f64().is_some_and(|used| used >= 100.0);
    let pw = if used_up(&rl["secondary_window"]) { &rl["secondary_window"] } else { &rl["primary_window"] };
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
    let week_used_up = data["seven_day"]["utilization"].as_f64().is_some_and(|used| used >= 100.0);
    let is_five_hour = data.get("five_hour").is_some_and(|v| v.is_object()) && !week_used_up;
    let window = data.get(if is_five_hour { "five_hour" } else { "seven_day" }).filter(|v| v.is_object());
    let reset_at = window.and_then(|w| w["resets_at"].as_str())
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).map(|at| at.timestamp());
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
        "reset_at": reset_at,
        "summary": summary,
        "queried_at_ms": now_ms()
    })
}

fn query_claude_usage() -> Value {
    let Some(home) = home_dir() else {
        return json!({"available": false, "source": "claude_local", "queried_at_ms": now_ms()});
    };
    let claude_dir = home.join(".claude");
    let creds_json = std::fs::read_to_string(claude_dir.join(".credentials.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .or_else(|| {
            #[cfg(target_os = "macos")]
            {
                run_command_with_timeout(
                    Path::new("/usr/bin/security"),
                    &["find-generic-password", "-s", "Claude Code-credentials", "-w"],
                    Duration::from_secs(2),
                )
                .and_then(|raw| serde_json::from_str::<Value>(raw.trim()).ok())
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        });
    if let Some(creds) = creds_json {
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

fn query_local_cli_usage(source: &str, available: bool) -> Value {
    if !available {
        return json!({ "available": false, "source": source, "queried_at_ms": now_ms() });
    }
    json!({ "available": true, "source": source, "summary": "Local CLI", "queried_at_ms": now_ms() })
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
        ExternalAgentId::OpenCode => query_local_cli_usage("opencode_local", available),
        ExternalAgentId::Dsh => query_local_cli_usage("dsh_local", available),
        ExternalAgentId::CursorAgent => query_local_cli_usage("cursor_agent_local", available),
        ExternalAgentId::KimiCode => query_local_cli_usage("kimi_code_local", available),
        ExternalAgentId::QwenCode => query_local_cli_usage("qwen_code_local", available),
        ExternalAgentId::CopilotCli => query_local_cli_usage("copilot_cli_local", available),
        ExternalAgentId::Goose => query_local_cli_usage("goose_local", available),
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
    let catalog_map = get_or_refresh_external_catalog(force_refresh);
    let targets: Vec<&ExternalAgentSpec> = SUPPORTED_EXTERNAL_AGENTS
        .iter()
        .filter(|spec| filter_agent.is_none_or(|target| spec.id == target))
        .collect();
    let results: Vec<Value> = std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|spec| {
                let cached_entry = catalog_map.get(spec.canonical_id).cloned();
                s.spawn(move || {
                    let available = cached_entry
                        .as_ref()
                        .and_then(|e| e.get("available"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let version = cached_entry
                        .as_ref()
                        .and_then(|e| e.get("version"))
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    let default_model_id = cached_entry
                        .as_ref()
                        .and_then(|e| e.get("default_model_id"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let default_reasoning_effort = cached_entry
                        .as_ref()
                        .and_then(|e| e.get("default_reasoning_effort"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let models = cached_entry
                        .as_ref()
                        .and_then(|e| e.get("models"))
                        .cloned()
                        .unwrap_or_else(|| json!([]));
                    let bin = if available {
                        resolve_agent_binary(spec)
                    } else {
                        None
                    };
                    let usage =
                        cached_usage(spec.id, bin.as_deref(), version.as_deref(), force_refresh);
                    json!({
                        "id": spec.canonical_id,
                        "display_name": spec.display_name,
                        "available": available,
                        "version": version,
                        "default_model_id": default_model_id,
                        "default_reasoning_effort": default_reasoning_effort,
                        "models": models,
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

/// The choices saved for each agent come before its own configuration.
/// Discovery is cached without them, so a new choice shows at once.
pub(crate) fn with_saved_choices(mut entries: Vec<Value>) -> Vec<Value> {
    for entry in &mut entries {
        let Some(agent) = entry["id"].as_str().and_then(ExternalAgentId::parse) else { continue };
        let profile = cached_agent_profile(agent.as_str());
        if let Some(id) = profile.default_model_id { entry["default_model_id"] = json!(id); }
        if let Some(effort) = profile.default_reasoning_effort { entry["default_reasoning_effort"] = json!(effort); }
        entry["enabled_model_ids"] = json!(profile.enabled_model_ids);
    }
    entries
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

/// Permission support is part of each backend's specification. The capability
/// editor can explain its scope without probing binaries, profiles or quotas.
pub(crate) fn permission_bridge_catalog() -> Vec<Value> {
    let builtin = nola_inventory_entry();
    let mut backends = Vec::with_capacity(1 + SUPPORTED_EXTERNAL_AGENTS.len());
    backends.push(json!({
        "id": builtin["id"],
        "display_name": builtin["display_name"],
        "capabilities": builtin["capabilities"],
    }));
    backends.extend(SUPPORTED_EXTERNAL_AGENTS.iter().map(|spec| json!({
        "id": spec.canonical_id,
        "display_name": spec.display_name,
        "capabilities": external_capabilities(spec),
    })));
    backends
}

fn external_capabilities(spec: &ExternalAgentSpec) -> Value {
    json!({
        "supports_permission_bridge": spec.supports_permission_bridge,
        "supports_cancel": spec.supports_cancel,
        "supports_resume": spec.supports_resume
    })
}

pub(crate) fn inventory_with_usage(_experts_only: bool, include_usage: bool) -> Vec<Value> {
    inventory_with_usage_refresh(false, include_usage)
}

pub(crate) fn inventory_with_usage_refresh(force_refresh: bool, include_usage: bool) -> Vec<Value> {
    if !include_usage {
        let catalog_map = get_or_refresh_external_catalog(force_refresh);
        return build_inventory_from_entries(&catalog_map, false);
    }
    let usage_entries = query_usage(None, force_refresh);
    let by_id: HashMap<String, Value> = usage_entries
        .into_iter()
        .filter_map(|entry| {
            let id = entry.get("id")?.as_str()?.to_string();
            Some((id, entry))
        })
        .collect();
    build_inventory_from_entries(&by_id, true)
}

fn build_inventory_from_entries(
    entries: &HashMap<String, Value>,
    include_usage_quota: bool,
) -> Vec<Value> {
    let mut backends = Vec::with_capacity(1 + SUPPORTED_EXTERNAL_AGENTS.len());
    backends.push(nola_inventory_entry());
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        let entry = entries.get(spec.canonical_id);
        let available = entry
            .and_then(|e| e.get("available"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version = entry
            .and_then(|e| e.get("version"))
            .cloned()
            .unwrap_or(Value::Null);
        let diagnostic = if available {
            Value::Null
        } else {
            json!(format!("{} binary not found on PATH", spec.binary_name))
        };
        let models = entry
            .and_then(|e| e.get("models"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let default_model_id = entry
            .and_then(|e| e.get("default_model_id"))
            .cloned()
            .unwrap_or(Value::Null);
        let default_reasoning_effort = entry
            .and_then(|e| e.get("default_reasoning_effort"))
            .cloned()
            .unwrap_or(Value::Null);
        let env_binding = cached_provider_env_binding(spec.canonical_id);
        let profile = cached_agent_profile(spec.canonical_id);
        let mut obj = json!({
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
            "environment_policy": env_binding.policy.as_str(),
            "environment_plugin_id": env_binding.plugin_id,
            "accent_light": spec.accent_light,
            "accent_dark": spec.accent_dark,
            "profile": {
                "custom_binary_path": profile.custom_binary_path,
                "extra_args": profile.extra_args,
                "env_vars": profile.env_vars,
                "secret_env_keys": profile.secret_env_keys,
                "enabled_model_ids": profile.enabled_model_ids,
            },
            "capabilities": external_capabilities(spec)
        });
        if include_usage_quota {
            let usage_quota = entry
                .and_then(|e| e.get("usage_quota"))
                .cloned()
                .unwrap_or(Value::Null);
            obj["usage_quota"] = usage_quota;
        }
        backends.push(obj);
    }
    with_saved_choices(backends)
}

pub(crate) fn is_external_backend(backend: Option<&str>) -> bool {
    is_supported_external_agent(backend)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExternalAgentStreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolStarted {
        call_id: String,
        name: String,
        arguments: Value,
    },
    ToolFinished {
        call_id: String,
        name: String,
        output: String,
        is_error: bool,
        cancelled: bool,
    },
    Diagnostic(String),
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

pub(crate) fn load_persisted_external_session_state(
    store: &nola_store::Store,
    conv_id: &str,
    backend_id: &str,
) -> (Option<String>, i64) {
    let key = external_session_kv_key(conv_id, backend_id);
    let Some(v) = store.get_kv(&key).ok().flatten() else {
        return (None, 0);
    };
    if let Some(sid) = v.as_str() {
        let trimmed = sid.trim();
        return ((!trimmed.is_empty()).then(|| trimmed.to_string()), 0);
    }
    let sid = v
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let last_synced_seq = v
        .get("last_synced_seq")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    (sid, last_synced_seq)
}

pub(crate) fn save_persisted_external_session_state(
    store: &nola_store::Store,
    conv_id: &str,
    backend_id: &str,
    session_id: &str,
    last_synced_seq: i64,
) {
    let sid = session_id.trim();
    if sid.is_empty() {
        return;
    }
    let key = external_session_kv_key(conv_id, backend_id);
    let _ = store.with_write_tx(|tx| {
        if !tx.conversation_deleted(conv_id)? {
            tx.set_kv(&key, &json!({
                "session_id": sid,
                "last_synced_seq": last_synced_seq.max(0),
            }))?;
        }
        Ok(())
    });
}

pub(crate) fn persist_external_turn_session_state(
    store: &nola_store::Store,
    conv_id: &str,
    user_prompt: &str,
    assistant_text: &str,
    turn_usage: &nola_types::TokenUsage,
) {
    let has_usage = turn_usage.usage_reported
        || turn_usage.input_tokens > 0
        || turn_usage.output_tokens > 0
        || turn_usage.cache_read_tokens > 0
        || turn_usage.cache_write_tokens > 0
        || turn_usage.reasoning_tokens > 0;
    let has_user = !user_prompt.trim().is_empty();
    let has_assistant = !assistant_text.trim().is_empty();
    if !has_usage && !has_user && !has_assistant {
        return;
    }
    let state_key = format!("session_state:{conv_id}");
    let _ = store.with_write_tx(|tx| {
        if tx.conversation_deleted(conv_id)? {
            return Ok(());
        }
        let mut state = tx.get_kv(&state_key)?.unwrap_or_else(|| json!({}));
        if !state.is_object() {
            state = json!({});
        }
        let Some(obj) = state.as_object_mut() else {
            return Ok(());
        };
        if !obj.get("history").is_some_and(Value::is_array) {
            obj.insert("history".into(), json!([]));
        }
        if !obj.get("policy").is_some_and(Value::is_object) {
            obj.insert(
                "policy".into(),
                serde_json::to_value(nola_engine::EffectivePolicy::default())?,
            );
        }
        if !obj.get("activated_tools").is_some_and(Value::is_array) {
            obj.insert("activated_tools".into(), json!([]));
        }
        if let Some(history) = obj.get_mut("history").and_then(Value::as_array_mut) {
            if has_user {
                history.push(serde_json::to_value(nola_types::HistoryMessage::User {
                    content: user_prompt.to_string(),
                    media: Vec::new(),
                })?);
            }
            if has_assistant {
                history.push(serde_json::to_value(
                    nola_types::HistoryMessage::Assistant {
                        content: assistant_text.to_string(),
                        reasoning: None,
                        tool_calls: Vec::new(),
                        continuation: None,
                    },
                )?);
            }
        }
        if has_usage {
            let mut cumulative: nola_types::TokenUsage = obj
                .get("usage")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            cumulative.input_tokens = cumulative
                .input_tokens
                .saturating_add(turn_usage.input_tokens);
            cumulative.output_tokens = cumulative
                .output_tokens
                .saturating_add(turn_usage.output_tokens);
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
            obj.insert("usage".into(), serde_json::to_value(&cumulative)?);
        }
        let next_rev = obj
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(1);
        obj.insert("revision".into(), json!(next_rev));
        tx.set_kv(&state_key, &state)
    });
}

#[derive(Default)]
struct ExternalStreamState {
    interrupted: bool,
    /// The last line reported the end of the turn.
    turn_finished: bool,
    claude_streamed_text_in_msg: bool,
    claude_streamed_thinking_in_msg: bool,
    claude_emitted_tool_ids: std::collections::HashSet<String>,
    claude_partial_tools: std::collections::HashMap<u64, (String, String, String)>,
    open_claude_tools: Vec<(String, String)>,
    codex_streamed_text_by_item: std::collections::HashMap<String, String>,
    codex_streamed_reasoning_by_item: std::collections::HashMap<String, String>,
    codex_streamed_item_ids: std::collections::HashSet<String>,
    codex_streamed_reasoning_item_ids: std::collections::HashSet<String>,
    codex_completed_text_items: usize,
    open_codex_tools: Vec<(String, String)>,
    opencode_streamed_part_ids: std::collections::HashSet<String>,
    opencode_streamed_text_by_part: std::collections::HashMap<String, String>,
    opencode_reported_tool_part_ids: std::collections::HashSet<String>,
    open_opencode_tools: Vec<(String, String)>,
    open_dsh_tools: Vec<(String, String)>,
    next_synth_tool_seq: usize,
    open_agy_tools: Vec<(String, String)>,
}

fn parse_tool_args_value(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                json!({})
            } else {
                serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| json!({ "raw": s }))
            }
        }
        Some(Value::Null) | None => json!({}),
        Some(other) => other.clone(),
    }
}

fn extract_tool_output_text(raw: Option<&Value>) -> String {
    match raw {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let texts: Vec<&str> = arr
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.get("text").and_then(Value::as_str))
                })
                .collect();
            if !texts.is_empty() {
                texts.join("\n")
            } else {
                serde_json::to_string(arr).unwrap_or_default()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn emit_codex_delta(
    state: &mut ExternalStreamState,
    item_id: Option<String>,
    delta: &str,
    is_reasoning: bool,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    let key = item_id.unwrap_or_else(|| "__default__".to_string());
    if is_reasoning {
        state.codex_streamed_reasoning_item_ids.insert(key.clone());
        state.codex_streamed_reasoning_by_item.entry(key).or_default().push_str(delta);
        events.push(ExternalAgentStreamEvent::ReasoningDelta(delta.to_string()));
    } else {
        if state.codex_streamed_item_ids.insert(key.clone()) && state.codex_completed_text_items > 0 {
            events.push(ExternalAgentStreamEvent::TextDelta("\n\n".to_string()));
        }
        state.codex_streamed_text_by_item.entry(key).or_default().push_str(delta);
        events.push(ExternalAgentStreamEvent::TextDelta(delta.to_string()));
    }
}

fn emit_codex_updated_item(
    state: &mut ExternalStreamState,
    item_id: Option<String>,
    delta: Option<&str>,
    full: Option<&str>,
    is_reasoning: bool,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    if let Some(d) = delta {
        emit_codex_delta(state, item_id, d, is_reasoning, events);
    } else if let Some(full) = full {
        let key = item_id.unwrap_or_else(|| "__default__".to_string());
        let map = if is_reasoning {
            &state.codex_streamed_reasoning_by_item
        } else {
            &state.codex_streamed_text_by_item
        };
        let prev_len = map
            .get(&key)
            .map(|p| if full.starts_with(p.as_str()) { p.len() } else { full.len() })
            .unwrap_or(0);
        if full.len() > prev_len {
            emit_codex_delta(state, Some(key), &full[prev_len..], is_reasoning, events);
        }
    }
}

fn emit_codex_completed_item(
    state: &mut ExternalStreamState,
    item_id: Option<String>,
    text: &str,
    is_reasoning: bool,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    if text.is_empty() {
        return;
    }
    let key = item_id.unwrap_or_else(|| "__default__".to_string());
    let (ids, by_item) = if is_reasoning {
        (&mut state.codex_streamed_reasoning_item_ids, &mut state.codex_streamed_reasoning_by_item)
    } else {
        (&mut state.codex_streamed_item_ids, &mut state.codex_streamed_text_by_item)
    };
    let make_ev = |s: String| {
        if is_reasoning {
            ExternalAgentStreamEvent::ReasoningDelta(s)
        } else {
            ExternalAgentStreamEvent::TextDelta(s)
        }
    };
    if ids.contains(&key) {
        if let Some(prev) = by_item.remove(&key) {
            if text.starts_with(prev.as_str()) && text.len() > prev.len() {
                events.push(make_ev(text[prev.len()..].to_string()));
            } else if prev.is_empty() {
                events.push(make_ev(text.to_string()));
            }
        }
    } else {
        if !is_reasoning && state.codex_completed_text_items > 0 {
            events.push(ExternalAgentStreamEvent::TextDelta("\n\n".to_string()));
        }
        ids.insert(key);
        events.push(make_ev(text.to_string()));
    }
    if !is_reasoning {
        state.codex_completed_text_items += 1;
    }
}

fn codex_tool_descriptor(item: &Value) -> Option<(String, Value)> {
    match item["type"].as_str().unwrap_or("") {
        "command_execution" | "commandExecution" => {
            let cmd = item["command"]
                .as_str()
                .map(ToString::to_string)
                .or_else(|| {
                    item["command"].as_array().map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                })
                .unwrap_or_default();
            Some(("bash".to_string(), json!({ "command": cmd })))
        }
        "mcp_tool_call" | "mcpToolCall" | "tool_call" | "toolCall" => {
            let server = item["server"]
                .as_str()
                .or_else(|| item["serverName"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let raw_name = item["tool"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("tool");
            let name = match server {
                Some(srv) if !raw_name.starts_with("mcp__") => format!("mcp__{srv}__{raw_name}"),
                _ => raw_name.to_string(),
            };
            let args = parse_tool_args_value(
                item.get("arguments")
                    .or_else(|| item.get("input"))
                    .or_else(|| item.get("args")),
            );
            Some((name, args))
        }
        "file_change" | "fileChange" => {
            let args = item
                .get("changes")
                .cloned()
                .unwrap_or_else(|| json!({}));
            Some(("file_change".to_string(), args))
        }
        _ => None,
    }
}

fn emit_codex_item_started(
    state: &mut ExternalStreamState,
    item: &Value,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    let Some((name, arguments)) = codex_tool_descriptor(item) else {
        return;
    };
    let call_id = item["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
            format!("codex_tool_{}", state.next_synth_tool_seq)
        });
    if !state.open_codex_tools.iter().any(|(id, _)| id == &call_id) {
        state.open_codex_tools.push((call_id.clone(), name.clone()));
        events.push(ExternalAgentStreamEvent::ToolStarted {
            call_id,
            name,
            arguments,
        });
    }
}

fn emit_codex_item_completed(
    state: &mut ExternalStreamState,
    item: &Value,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    let Some((desc_name, desc_args)) = codex_tool_descriptor(item) else {
        return;
    };
    let explicit_id = item["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let matched = if let Some(eid) = explicit_id {
        state
            .open_codex_tools
            .iter()
            .position(|(id, _)| id == eid)
            .map(|idx| state.open_codex_tools.remove(idx))
    } else {
        state.open_codex_tools.pop()
    };
    let (call_id, name) = match matched {
        Some((id, n)) => (id, n),
        None => {
            let cid = explicit_id
                .map(ToString::to_string)
                .unwrap_or_else(|| {
                    state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
                    format!("codex_tool_{}", state.next_synth_tool_seq)
                });
            events.push(ExternalAgentStreamEvent::ToolStarted {
                call_id: cid.clone(),
                name: desc_name.clone(),
                arguments: desc_args,
            });
            (cid, desc_name)
        }
    };
    let status = item["status"].as_str().unwrap_or("");
    let exit_code = item
        .get("exit_code")
        .or_else(|| item.get("exitCode"))
        .and_then(Value::as_i64);
    let has_err_field = item.get("error").is_some_and(|e| !e.is_null());
    let is_error = matches!(
        status.to_ascii_lowercase().as_str(),
        "failed" | "declined" | "error"
    ) || exit_code.is_some_and(|c| c != 0)
        || has_err_field;
    let output = extract_tool_output_text(
        item.get("aggregated_output")
            .or_else(|| item.get("aggregatedOutput"))
            .or_else(|| item.get("output"))
            .or_else(|| item.get("result"))
            .or_else(|| item.pointer("/error/message"))
            .or_else(|| item.get("error")),
    );
    events.push(ExternalAgentStreamEvent::ToolFinished {
        cancelled: external_interrupted(status),
        call_id,
        name,
        output,
        is_error,
    });
}

fn external_interrupted(status: &str) -> bool {
    status.eq_ignore_ascii_case("interrupted")
        || status.eq_ignore_ascii_case("cancelled")
        || status.eq_ignore_ascii_case("canceled")
}

// Codex can include the last item snapshot in the turn envelope. Only accept
// explicit terminal records for still-open IDs. A whole-turn result, by
// itself, is not evidence that any one command succeeded.
fn observe_codex_turn_end(
    state: &mut ExternalStreamState,
    turn: &Value,
    events: &mut Vec<ExternalAgentStreamEvent>,
) {
    state.interrupted |= turn["status"].as_str().is_some_and(external_interrupted);
    for item in turn["items"].as_array().into_iter().flatten() {
        let Some(id) = item["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        if !state.open_codex_tools.iter().any(|(open, _)| open == id) { continue; }
        let status = item["status"].as_str().unwrap_or_default();
        if external_interrupted(status)
            || matches!(status.to_ascii_lowercase().as_str(), "completed" | "failed" | "declined" | "error")
        {
            emit_codex_item_completed(state, item, events);
        }
    }
}

fn parse_external_stream_line_with_state(
    backend: &str,
    line: &str,
    state: &mut ExternalStreamState,
) -> Vec<ExternalAgentStreamEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return vec![ExternalAgentStreamEvent::Diagnostic(format!("{line}\n"))];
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
                    let next_tool_name = su
                        .pointer("/tool_call/name")
                        .and_then(Value::as_str)
                        .or_else(|| su["tool_name"].as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(td) = su["thinking_delta"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(td.to_string()));
                    }
                    if let Some(tool_name) = next_tool_name {
                        let call_id = su
                            .pointer("/tool_call/id")
                            .and_then(Value::as_str)
                            .or_else(|| su["call_id"].as_str())
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
                                format!("agy_tool_{}", state.next_synth_tool_seq)
                            });
                        let raw_args = su
                            .pointer("/tool_call/arguments")
                            .or_else(|| su.pointer("/tool_call/args"))
                            .or_else(|| su.pointer("/tool_call/arguments_json"))
                            .or_else(|| su.pointer("/tool_call/args_json"));
                        let arguments = match raw_args {
                            Some(Value::String(s)) => {
                                serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({"raw": s}))
                            }
                            Some(other) => other.clone(),
                            None => json!({}),
                        };
                        state.open_agy_tools.push((call_id.clone(), tool_name.to_string()));
                        events.push(ExternalAgentStreamEvent::ToolStarted {
                            call_id,
                            name: tool_name.to_string(),
                            arguments,
                        });
                    }
                    if let Some(tr) = su.get("tool_result").filter(|v| v.is_object()) {
                        let explicit_id = tr["id"]
                            .as_str()
                            .or_else(|| tr["call_id"].as_str())
                            .filter(|s| !s.is_empty());
                        let explicit_name = tr["name"]
                            .as_str()
                            .or_else(|| tr["tool_name"].as_str())
                            .filter(|s| !s.is_empty());
                        let matched = if let Some(eid) = explicit_id {
                            state
                                .open_agy_tools
                                .iter()
                                .position(|(id, _)| id == eid)
                                .map(|idx| state.open_agy_tools.remove(idx))
                        } else {
                            state.open_agy_tools.pop()
                        };
                        let call_id = explicit_id
                            .map(ToString::to_string)
                            .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                            .unwrap_or_else(|| "agy_tool".to_string());
                        let name = explicit_name
                            .map(ToString::to_string)
                            .or_else(|| matched.map(|(_, n)| n))
                            .unwrap_or_else(|| "tool".to_string());
                        let output = tr["output"]
                            .as_str()
                            .or_else(|| tr["content"].as_str())
                            .or_else(|| tr["result"].as_str())
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                tr.get("output")
                                    .or_else(|| tr.get("content"))
                                    .or_else(|| tr.get("result"))
                                    .map(Value::to_string)
                                    .unwrap_or_default()
                            });
                        let is_error = tr["is_error"].as_bool().unwrap_or(false)
                            || tr["status"].as_str().is_some_and(|s| {
                                s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("failed")
                            });
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: tr["status"].as_str().is_some_and(external_interrupted),
                            call_id,
                            name,
                            output,
                            is_error,
                        });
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
                "stream_event" => {
                    let ev = &v["event"];
                    match ev["type"].as_str().unwrap_or("") {
                        "message_start" => {
                            state.claude_streamed_text_in_msg = false;
                            state.claude_streamed_thinking_in_msg = false;
                            if let Some(m) = ev
                                .pointer("/message/model")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                            {
                                events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
                            }
                        }
                        "content_block_start" => {
                            let cb = &ev["content_block"];
                            if cb["type"].as_str() == Some("tool_use") {
                                if let Some(name) = cb["name"].as_str().filter(|s| !s.is_empty()) {
                                    let idx = ev["index"].as_u64().unwrap_or(0);
                                    let call_id = cb["id"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(ToString::to_string)
                                        .unwrap_or_else(|| {
                                            state.next_synth_tool_seq =
                                                state.next_synth_tool_seq.saturating_add(1);
                                            format!("claude_tool_{}", state.next_synth_tool_seq)
                                        });
                                    let init_input = cb
                                        .get("input")
                                        .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                                        .map(Value::to_string)
                                        .unwrap_or_default();
                                    state.claude_partial_tools.insert(
                                        idx,
                                        (call_id, name.to_string(), init_input),
                                    );
                                }
                            }
                        }
                        "content_block_delta" => {
                            let delta = &ev["delta"];
                            match delta["type"].as_str().unwrap_or("") {
                                "text_delta" => {
                                    if let Some(t) =
                                        delta["text"].as_str().filter(|s| !s.is_empty())
                                    {
                                        state.claude_streamed_text_in_msg = true;
                                        events.push(ExternalAgentStreamEvent::TextDelta(
                                            t.to_string(),
                                        ));
                                    }
                                }
                                "thinking_delta" => {
                                    if let Some(t) =
                                        delta["thinking"].as_str().filter(|s| !s.is_empty())
                                    {
                                        state.claude_streamed_thinking_in_msg = true;
                                        events.push(ExternalAgentStreamEvent::ReasoningDelta(
                                            t.to_string(),
                                        ));
                                    }
                                }
                                "input_json_delta" => {
                                    if let Some(part) = delta["partial_json"].as_str() {
                                        let idx = ev["index"].as_u64().unwrap_or(0);
                                        if let Some(entry) = state.claude_partial_tools.get_mut(&idx)
                                        {
                                            entry.2.push_str(part);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        "content_block_stop" => {
                            let idx = ev["index"].as_u64().unwrap_or(0);
                            if let Some((call_id, name, raw_json)) =
                                state.claude_partial_tools.remove(&idx)
                            {
                                if state.claude_emitted_tool_ids.insert(call_id.clone()) {
                                    let arguments = if raw_json.trim().is_empty() {
                                        json!({})
                                    } else {
                                        serde_json::from_str::<Value>(raw_json.trim())
                                            .unwrap_or_else(|_| json!({ "raw": raw_json }))
                                    };
                                    state.open_claude_tools.push((call_id.clone(), name.clone()));
                                    events.push(ExternalAgentStreamEvent::ToolStarted {
                                        call_id,
                                        name,
                                        arguments,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "assistant" => {
                    if let Some(m) = v
                        .pointer("/message/model")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
                    }
                    if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                        for block in blocks {
                            match block["type"].as_str().unwrap_or("") {
                                "thinking" => {
                                    if !state.claude_streamed_thinking_in_msg {
                                        if let Some(t) =
                                            block["thinking"].as_str().filter(|s| !s.is_empty())
                                        {
                                            events.push(ExternalAgentStreamEvent::ReasoningDelta(
                                                t.to_string(),
                                            ));
                                        }
                                    }
                                }
                                "text" => {
                                    if !state.claude_streamed_text_in_msg {
                                        if let Some(t) =
                                            block["text"].as_str().filter(|s| !s.is_empty())
                                        {
                                            events.push(ExternalAgentStreamEvent::TextDelta(
                                                t.to_string(),
                                            ));
                                        }
                                    }
                                }
                                "tool_use" => {
                                    if let Some(name) =
                                        block["name"].as_str().filter(|s| !s.is_empty())
                                    {
                                        let call_id = block["id"]
                                            .as_str()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(ToString::to_string)
                                            .unwrap_or_else(|| {
                                                state.next_synth_tool_seq =
                                                    state.next_synth_tool_seq.saturating_add(1);
                                                format!("claude_tool_{}", state.next_synth_tool_seq)
                                            });
                                        if state.claude_emitted_tool_ids.insert(call_id.clone()) {
                                            let arguments =
                                                parse_tool_args_value(block.get("input"));
                                            state
                                                .open_claude_tools
                                                .push((call_id.clone(), name.to_string()));
                                            events.push(ExternalAgentStreamEvent::ToolStarted {
                                                call_id,
                                                name: name.to_string(),
                                                arguments,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    state.claude_streamed_text_in_msg = false;
                    state.claude_streamed_thinking_in_msg = false;
                    // Per-message `assistant` usage is superseded by the cumulative `result` event;
                    // emit usage only from `result` so turn totals are never double-counted.
                }
                "user" => {
                    if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                        for block in blocks {
                            if block["type"].as_str() == Some("tool_result") {
                                let explicit_id = block["tool_use_id"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty());
                                let matched = if let Some(eid) = explicit_id {
                                    state
                                        .open_claude_tools
                                        .iter()
                                        .position(|(id, _)| id == eid)
                                        .map(|idx| state.open_claude_tools.remove(idx))
                                } else {
                                    state.open_claude_tools.pop()
                                };
                                let call_id = explicit_id
                                    .map(ToString::to_string)
                                    .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                                    .unwrap_or_else(|| "claude_tool".to_string());
                                let name = matched
                                    .map(|(_, n)| n)
                                    .unwrap_or_else(|| "tool".to_string());
                                let output = extract_tool_output_text(block.get("content"));
                                let is_error = block["is_error"].as_bool().unwrap_or(false);
                                events.push(ExternalAgentStreamEvent::ToolFinished {
                                    cancelled: false,
                                    call_id,
                                    name,
                                    output,
                                    is_error,
                                });
                            }
                        }
                    }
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
            fn item_id_from(val: &Value) -> Option<String> {
                val.pointer("/item/id")
                    .and_then(Value::as_str)
                    .or_else(|| val["item_id"].as_str())
                    .or_else(|| val["itemId"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            }
            fn delta_str_from(val: &Value) -> Option<&str> {
                val["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        val.pointer("/delta/text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        val.pointer("/item/delta")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
            }
            match v["type"].as_str().unwrap_or("") {
                "thread.started" => {
                    if let Some(tid) = v["thread_id"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::SessionStarted(tid.to_string()));
                    }
                }
                "item.started" => {
                    emit_codex_item_started(state, &v["item"], &mut events);
                }
                "item.updated" => {
                    let item = &v["item"];
                    let item_id = item_id_from(&v);
                    let delta = delta_str_from(&v);
                    let full = item["text"].as_str().filter(|s| !s.is_empty());
                    match item["type"].as_str().unwrap_or("") {
                        "agent_message" | "agentMessage" => {
                            emit_codex_updated_item(state, item_id, delta, full, false, &mut events);
                        }
                        "reasoning" => {
                            emit_codex_updated_item(state, item_id, delta, full, true, &mut events);
                        }
                        _ => {}
                    }
                }
                "item.agentMessage.delta"
                | "item/agentMessage/delta"
                | "response.output_text.delta" => {
                    if let Some(d) = delta_str_from(&v)
                        .or_else(|| v["text"].as_str().filter(|s| !s.is_empty()))
                    {
                        emit_codex_delta(state, item_id_from(&v), d, false, &mut events);
                    }
                }
                "item.reasoning.summaryTextDelta"
                | "item/reasoning/summaryTextDelta"
                | "item.reasoning.textDelta"
                | "item/reasoning/textDelta"
                | "response.reasoning_summary_text.delta" => {
                    if let Some(d) = delta_str_from(&v)
                        .or_else(|| v["text"].as_str().filter(|s| !s.is_empty()))
                    {
                        emit_codex_delta(state, item_id_from(&v), d, true, &mut events);
                    }
                }
                "item.completed" => {
                    let item = &v["item"];
                    let item_id = item_id_from(&v);
                    match item["type"].as_str().unwrap_or("") {
                        "agent_message" | "agentMessage" => {
                            if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                                emit_codex_completed_item(state, item_id, t, false, &mut events);
                            }
                        }
                        "reasoning" => {
                            if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                                emit_codex_completed_item(state, item_id, t, true, &mut events);
                            }
                        }
                        _ => {
                            emit_codex_item_completed(state, item, &mut events);
                        }
                    }
                }
                "turn.completed" => {
                    observe_codex_turn_end(state, v.get("turn").unwrap_or(&v), &mut events);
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
                    for (open_id, open_name) in state.open_codex_tools.drain(..) {
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id: open_id,
                            name: open_name,
                            output: String::new(),
                            is_error: true,
                        });
                    }
                    let msg = v["message"]
                        .as_str()
                        .or_else(|| v.pointer("/error/message").and_then(Value::as_str))
                        .unwrap_or("Codex execution failed");
                    events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                }
                _ => {
                    if let Some(t) = v
                        .pointer("/delta/text")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        emit_codex_delta(state, item_id_from(&v), t, false, &mut events);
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
            let part_id = v
                .pointer("/part/id")
                .and_then(Value::as_str)
                .or_else(|| v["partID"].as_str())
                .or_else(|| v["part_id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if ev_type == "error" || part_type == "error" {
                for (open_id, open_name) in state.open_opencode_tools.drain(..) {
                    events.push(ExternalAgentStreamEvent::ToolFinished {
                        cancelled: false,
                        call_id: open_id,
                        name: open_name,
                        output: String::new(),
                        is_error: true,
                    });
                }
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
            } else if matches!(ev_type, "tool_use" | "tool_call" | "tool_result")
                || matches!(part_type, "tool_use" | "tool_call" | "tool")
            {
                let raw_tool_name = v
                    .pointer("/part/tool")
                    .and_then(Value::as_str)
                    .or_else(|| v.pointer("/part/name").and_then(Value::as_str))
                    .or_else(|| v["tool"].as_str())
                    .or_else(|| v["name"].as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("tool");
                let inner_code_tool = if raw_tool_name == "execute" {
                    v.pointer("/part/state/metadata/metadata/toolCalls/0/tool")
                        .or_else(|| v.pointer("/part/metadata/metadata/toolCalls/0/tool"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                } else {
                    None
                };
                let tool_name = inner_code_tool.unwrap_or(raw_tool_name);
                let call_id = v
                    .pointer("/part/callID")
                    .and_then(Value::as_str)
                    .or_else(|| v.pointer("/part/callId").and_then(Value::as_str))
                    .or_else(|| v["callID"].as_str())
                    .or_else(|| v["call_id"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| part_id.clone())
                    .unwrap_or_else(|| {
                        state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
                        format!("opencode_tool_{}", state.next_synth_tool_seq)
                    });
                let status = v
                    .pointer("/part/state/status")
                    .and_then(Value::as_str)
                    .or_else(|| v["status"].as_str())
                    .unwrap_or("");
                if state.opencode_reported_tool_part_ids.insert(call_id.clone()) {
                    let arguments = parse_tool_args_value(
                        v.pointer("/part/state/input")
                            .or_else(|| v.pointer("/part/input"))
                            .or_else(|| v.get("input")),
                    );
                    state
                        .open_opencode_tools
                        .push((call_id.clone(), tool_name.to_string()));
                    events.push(ExternalAgentStreamEvent::ToolStarted {
                        call_id: call_id.clone(),
                        name: tool_name.to_string(),
                        arguments,
                    });
                }
                if ev_type == "tool_result"
                    || external_interrupted(status)
                    || matches!(
                        status.to_ascii_lowercase().as_str(),
                        "completed" | "error" | "failed"
                    )
                {
                    let removed = state
                        .open_opencode_tools
                        .iter()
                        .position(|(id, _)| id == &call_id)
                        .map(|idx| state.open_opencode_tools.remove(idx));
                    if removed.is_some() || ev_type == "tool_result" {
                        let name = removed
                            .map(|(_, n)| n)
                            .unwrap_or_else(|| tool_name.to_string());
                        let is_error = matches!(
                            status.to_ascii_lowercase().as_str(),
                            "error" | "failed"
                        ) || v
                            .pointer("/part/state/error")
                            .is_some_and(|e| !e.is_null());
                        let output = extract_tool_output_text(
                            v.pointer("/part/state/output")
                                .or_else(|| v.pointer("/part/state/error"))
                                .or_else(|| v.pointer("/part/output"))
                                .or_else(|| v.get("output"))
                                .or_else(|| v.get("result")),
                        );
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: external_interrupted(status),
                            call_id,
                            name,
                            output,
                            is_error,
                        });
                    }
                }
            } else if let Some(delta) = v
                .pointer("/part/delta")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| v["delta"].as_str().filter(|s| !s.is_empty()))
            {
                if let Some(pid) = part_id {
                    state.opencode_streamed_part_ids.insert(pid.clone());
                    state
                        .opencode_streamed_text_by_part
                        .entry(pid)
                        .or_default()
                        .push_str(delta);
                }
                if ev_type == "reasoning" || part_type == "reasoning" {
                    events.push(ExternalAgentStreamEvent::ReasoningDelta(delta.to_string()));
                } else {
                    events.push(ExternalAgentStreamEvent::TextDelta(delta.to_string()));
                }
            } else if let Some(full) = v
                .pointer("/part/text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| v["text"].as_str().filter(|s| !s.is_empty()))
            {
                let is_reasoning = ev_type == "reasoning" || part_type == "reasoning";
                let to_emit: Option<String> = if let Some(pid) = part_id {
                    if state.opencode_streamed_part_ids.contains(&pid) {
                        let prev = state
                            .opencode_streamed_text_by_part
                            .entry(pid)
                            .or_default();
                        if full.starts_with(prev.as_str()) && full.len() > prev.len() {
                            let suffix = full[prev.len()..].to_string();
                            prev.push_str(&suffix);
                            Some(suffix)
                        } else {
                            None
                        }
                    } else {
                        state.opencode_streamed_part_ids.insert(pid.clone());
                        state
                            .opencode_streamed_text_by_part
                            .insert(pid, full.to_string());
                        Some(full.to_string())
                    }
                } else {
                    Some(full.to_string())
                };
                if let Some(t) = to_emit {
                    if is_reasoning {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(t));
                    } else {
                        events.push(ExternalAgentStreamEvent::TextDelta(t));
                    }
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
                "tool_call" | "tool_use" => {
                    let call_id = v["callId"]
                        .as_str()
                        .or_else(|| v["call_id"].as_str())
                        .or_else(|| v["id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| {
                            state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
                            format!("dsh_tool_{}", state.next_synth_tool_seq)
                        });
                    let name = v["tool"]
                        .as_str()
                        .or_else(|| v["name"].as_str())
                        .or_else(|| v.pointer("/tool_call/name").and_then(Value::as_str))
                        .unwrap_or("tool");
                    let arguments = parse_tool_args_value(
                        v.get("input")
                            .or_else(|| v.get("arguments"))
                            .or_else(|| v.pointer("/tool_call/arguments")),
                    );
                    state.open_dsh_tools.push((call_id.clone(), name.to_string()));
                    events.push(ExternalAgentStreamEvent::ToolStarted {
                        call_id,
                        name: name.to_string(),
                        arguments,
                    });
                }
                "tool_result" => {
                    let explicit_id = v["callId"]
                        .as_str()
                        .or_else(|| v["call_id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let matched = if let Some(eid) = explicit_id {
                        state
                            .open_dsh_tools
                            .iter()
                            .position(|(id, _)| id == eid)
                            .map(|idx| state.open_dsh_tools.remove(idx))
                    } else {
                        state.open_dsh_tools.pop()
                    };
                    let call_id = explicit_id
                        .map(ToString::to_string)
                        .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                        .unwrap_or_else(|| "dsh_tool".to_string());
                    let name = v["tool"]
                        .as_str()
                        .or_else(|| v["name"].as_str())
                        .map(ToString::to_string)
                        .or_else(|| matched.map(|(_, n)| n))
                        .unwrap_or_else(|| "tool".to_string());
                    let is_error = v["status"]
                        .as_str()
                        .is_some_and(|s| {
                            s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("failed")
                        })
                        || v["is_error"].as_bool() == Some(true)
                        || v.get("error").is_some_and(|e| !e.is_null());
                    let output = extract_tool_output_text(
                        v.get("result")
                            .or_else(|| v.pointer("/error/message"))
                            .or_else(|| v.get("error"))
                            .or_else(|| v.get("output")),
                    );
                    events.push(ExternalAgentStreamEvent::ToolFinished {
                        cancelled: v["status"].as_str().is_some_and(external_interrupted),
                        call_id,
                        name,
                        output,
                        is_error,
                    });
                }
                "status" => {
                    if v["phase"].as_str() == Some("step_end") {
                        if let Some(usage) = v.get("usage").and_then(|u| {
                            parse_usage_object(
                                u,
                                &["inputTokens", "input_tokens"],
                                &["outputTokens", "output_tokens"],
                                &["cacheReadTokens", "cache_read_tokens"],
                                &["cacheWriteTokens", "cache_write_tokens"],
                                &["reasoningTokens", "reasoning_tokens"],
                            )
                        }) {
                            if usage.input_tokens > 0 || usage.output_tokens > 0 {
                                events.push(ExternalAgentStreamEvent::Usage(usage));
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
                    for (open_id, open_name) in state.open_dsh_tools.drain(..) {
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id: open_id,
                            name: open_name,
                            output: String::new(),
                            is_error: true,
                        });
                    }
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
        ExternalAgentId::QwenCode => {
            parse_claude_compatible_stream_json(&v, state, &mut events, "Qwen Code");
        }
        ExternalAgentId::CursorAgent => {
            if let Some(sid) = v["session_id"]
                .as_str()
                .or_else(|| v["sessionId"].as_str())
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            match v["type"].as_str().unwrap_or("") {
                "thinking" => {
                    if let Some(t) = v["text"]
                        .as_str()
                        .or_else(|| v["thinking"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                    }
                }
                "tool_call" => {
                    let subtype = v["subtype"].as_str().unwrap_or("");
                    let tc_obj = v.get("tool_call").and_then(Value::as_object);
                    let (tool_key, tc_body) = tc_obj
                        .and_then(|map| map.iter().next().map(|(k, val)| (k.as_str(), val)))
                        .unwrap_or(("tool", &Value::Null));
                    let name = tc_body["name"]
                        .as_str()
                        .or_else(|| tc_body["tool"].as_str())
                        .or_else(|| v["name"].as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(tool_key);
                    let explicit_id = v["call_id"]
                        .as_str()
                        .or_else(|| v["callId"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if subtype.eq_ignore_ascii_case("completed")
                        || subtype.eq_ignore_ascii_case("error")
                        || subtype.eq_ignore_ascii_case("failed")
                    {
                        let matched = if let Some(eid) = explicit_id {
                            state
                                .open_claude_tools
                                .iter()
                                .position(|(id, _)| id == eid)
                                .map(|idx| state.open_claude_tools.remove(idx))
                        } else {
                            state.open_claude_tools.pop()
                        };
                        let call_id = explicit_id
                            .map(ToString::to_string)
                            .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                            .unwrap_or_else(|| "cursor_tool".to_string());
                        let final_name = matched
                            .map(|(_, n)| n)
                            .unwrap_or_else(|| name.to_string());
                        let is_error = subtype.eq_ignore_ascii_case("error")
                            || subtype.eq_ignore_ascii_case("failed")
                            || tc_body.get("result").and_then(|r| r.get("error")).is_some_and(|e| !e.is_null())
                            || v["is_error"].as_bool() == Some(true);
                        let output = extract_tool_output_text(
                            tc_body
                                .get("result")
                                .or_else(|| v.get("result"))
                                .or_else(|| v.get("output")),
                        );
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id,
                            name: final_name,
                            output,
                            is_error,
                        });
                    } else {
                        let call_id = explicit_id
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                state.next_synth_tool_seq =
                                    state.next_synth_tool_seq.saturating_add(1);
                                format!("cursor_tool_{}", state.next_synth_tool_seq)
                            });
                        if state.claude_emitted_tool_ids.insert(call_id.clone()) {
                            let arguments = parse_tool_args_value(
                                tc_body
                                    .get("args")
                                    .or_else(|| tc_body.get("arguments"))
                                    .or_else(|| v.get("args")),
                            );
                            state
                                .open_claude_tools
                                .push((call_id.clone(), name.to_string()));
                            events.push(ExternalAgentStreamEvent::ToolStarted {
                                call_id,
                                name: name.to_string(),
                                arguments,
                            });
                        }
                    }
                }
                _ => {
                    parse_claude_compatible_stream_json(&v, state, &mut events, "Cursor Agent");
                }
            }
        }
        ExternalAgentId::KimiCode => {
            if let Some(sid) = v["session_id"]
                .as_str()
                .or_else(|| v["sessionId"].as_str())
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            if let Some(m) = v["model"].as_str().filter(|s| !s.is_empty()) {
                events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
            }
            if v.get("role").and_then(Value::as_str).is_some() {
                match v["role"].as_str().unwrap_or("") {
                    "assistant" => {
                        if let Some(r) = v["reasoning_content"]
                            .as_str()
                            .or_else(|| v["thinking"].as_str())
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ExternalAgentStreamEvent::ReasoningDelta(r.to_string()));
                        }
                        match v.get("content") {
                            Some(Value::String(t)) if !t.is_empty() => {
                                events.push(ExternalAgentStreamEvent::TextDelta(t.clone()));
                            }
                            Some(Value::Array(parts)) => {
                                for p in parts {
                                    match p["type"].as_str().unwrap_or("") {
                                        "think" | "thinking" | "reasoning" => {
                                            if let Some(t) = p["think"]
                                                .as_str()
                                                .or_else(|| p["thinking"].as_str())
                                                .or_else(|| p["text"].as_str())
                                                .filter(|s| !s.is_empty())
                                            {
                                                events.push(ExternalAgentStreamEvent::ReasoningDelta(
                                                    t.to_string(),
                                                ));
                                            }
                                        }
                                        "text" => {
                                            if let Some(t) = p["text"].as_str().filter(|s| !s.is_empty()) {
                                                events.push(ExternalAgentStreamEvent::TextDelta(
                                                    t.to_string(),
                                                ));
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                        if let Some(tcs) = v.get("tool_calls").and_then(Value::as_array) {
                            for tc in tcs {
                                let name = tc
                                    .pointer("/function/name")
                                    .and_then(Value::as_str)
                                    .or_else(|| tc["name"].as_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("tool");
                                let call_id = tc["id"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(ToString::to_string)
                                    .unwrap_or_else(|| {
                                        state.next_synth_tool_seq =
                                            state.next_synth_tool_seq.saturating_add(1);
                                        format!("kimi_tool_{}", state.next_synth_tool_seq)
                                    });
                                let arguments = parse_tool_args_value(
                                    tc.pointer("/function/arguments")
                                        .or_else(|| tc.get("arguments")),
                                );
                                state
                                    .open_claude_tools
                                    .push((call_id.clone(), name.to_string()));
                                events.push(ExternalAgentStreamEvent::ToolStarted {
                                    call_id,
                                    name: name.to_string(),
                                    arguments,
                                });
                            }
                        }
                    }
                    "tool" => {
                        let explicit_id = v["tool_call_id"]
                            .as_str()
                            .or_else(|| v["call_id"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let matched = if let Some(eid) = explicit_id {
                            state
                                .open_claude_tools
                                .iter()
                                .position(|(id, _)| id == eid)
                                .map(|idx| state.open_claude_tools.remove(idx))
                        } else {
                            state.open_claude_tools.pop()
                        };
                        let call_id = explicit_id
                            .map(ToString::to_string)
                            .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                            .unwrap_or_else(|| "kimi_tool".to_string());
                        let name = v["name"]
                            .as_str()
                            .map(ToString::to_string)
                            .or_else(|| matched.map(|(_, n)| n))
                            .unwrap_or_else(|| "tool".to_string());
                        let output = extract_tool_output_text(v.get("content"));
                        let is_error = v["is_error"].as_bool().unwrap_or(false);
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id,
                            name,
                            output,
                            is_error,
                        });
                    }
                    _ => {}
                }
            } else {
                parse_claude_compatible_stream_json(&v, state, &mut events, "Kimi Code");
            }
        }
        ExternalAgentId::CopilotCli | ExternalAgentId::Goose => {
            let label = if agent == ExternalAgentId::CopilotCli {
                "GitHub Copilot CLI"
            } else {
                "Goose"
            };
            if let Some(sid) = v["session_id"]
                .as_str()
                .or_else(|| v["sessionId"].as_str())
                .or_else(|| v.pointer("/session/id").and_then(Value::as_str))
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
            }
            if let Some(m) = v["model"]
                .as_str()
                .or_else(|| v.pointer("/message/model").and_then(Value::as_str))
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
            }
            match v["type"].as_str().unwrap_or("") {
                "message" => {
                    let msg = v.get("message").unwrap_or(&v);
                    let role = msg["role"].as_str().unwrap_or("");
                    if let Some(blocks) = msg["content"].as_array() {
                        for block in blocks {
                            match block["type"].as_str().unwrap_or("") {
                                "text" if role != "user" => {
                                    if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                                        events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                                    }
                                }
                                "thinking" | "reasoning" => {
                                    if let Some(t) = block["thinking"]
                                        .as_str()
                                        .or_else(|| block["text"].as_str())
                                        .filter(|s| !s.is_empty())
                                    {
                                        events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                                    }
                                }
                                "toolRequest" | "tool_request" | "tool_use" => {
                                    let req = block.get("toolCall").and_then(|tc| tc.get("value")).unwrap_or(block);
                                    let name = req["name"]
                                        .as_str()
                                        .or_else(|| block["name"].as_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("tool");
                                    let call_id = block["id"]
                                        .as_str()
                                        .or_else(|| req["id"].as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(ToString::to_string)
                                        .unwrap_or_else(|| {
                                            state.next_synth_tool_seq =
                                                state.next_synth_tool_seq.saturating_add(1);
                                            format!("ext_tool_{}", state.next_synth_tool_seq)
                                        });
                                    let arguments = parse_tool_args_value(
                                        req.get("arguments").or_else(|| block.get("input")),
                                    );
                                    state.open_claude_tools.push((call_id.clone(), name.to_string()));
                                    events.push(ExternalAgentStreamEvent::ToolStarted {
                                        call_id,
                                        name: name.to_string(),
                                        arguments,
                                    });
                                }
                                "toolResponse" | "tool_response" | "tool_result" => {
                                    let explicit_id = block["id"]
                                        .as_str()
                                        .or_else(|| block["tool_use_id"].as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty());
                                    let matched = if let Some(eid) = explicit_id {
                                        state
                                            .open_claude_tools
                                            .iter()
                                            .position(|(id, _)| id == eid)
                                            .map(|idx| state.open_claude_tools.remove(idx))
                                    } else {
                                        state.open_claude_tools.pop()
                                    };
                                    let call_id = explicit_id
                                        .map(ToString::to_string)
                                        .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                                        .unwrap_or_else(|| "ext_tool".to_string());
                                    let name = matched
                                        .map(|(_, n)| n)
                                        .unwrap_or_else(|| "tool".to_string());
                                    let is_error = block["is_error"].as_bool().unwrap_or(false)
                                        || block.pointer("/toolResult/status").and_then(Value::as_str)
                                            == Some("error");
                                    let output = extract_tool_output_text(
                                        block
                                            .pointer("/toolResult/value")
                                            .or_else(|| block.get("content"))
                                            .or_else(|| block.get("output")),
                                    );
                                    events.push(ExternalAgentStreamEvent::ToolFinished {
                                        cancelled: false,
                                        call_id,
                                        name,
                                        output,
                                        is_error,
                                    });
                                }
                                _ => {}
                            }
                        }
                    } else if role != "user" {
                        if let Some(t) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                            events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                        }
                    }
                }
                "tool.execution_start" | "tool_call" | "tool_use" => {
                    let data = v.get("data").unwrap_or(&v);
                    let name = data["toolName"]
                        .as_str()
                        .or_else(|| data["name"].as_str())
                        .or_else(|| data["tool"].as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("tool");
                    let call_id = data["toolCallId"]
                        .as_str()
                        .or_else(|| data["call_id"].as_str())
                        .or_else(|| data["id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| {
                            state.next_synth_tool_seq = state.next_synth_tool_seq.saturating_add(1);
                            format!("ext_tool_{}", state.next_synth_tool_seq)
                        });
                    let arguments = parse_tool_args_value(
                        data.get("arguments").or_else(|| data.get("input")),
                    );
                    state.open_claude_tools.push((call_id.clone(), name.to_string()));
                    events.push(ExternalAgentStreamEvent::ToolStarted {
                        call_id,
                        name: name.to_string(),
                        arguments,
                    });
                }
                "tool.execution_complete" | "tool_result" => {
                    let data = v.get("data").unwrap_or(&v);
                    let explicit_id = data["toolCallId"]
                        .as_str()
                        .or_else(|| data["call_id"].as_str())
                        .or_else(|| data["id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let matched = if let Some(eid) = explicit_id {
                        state
                            .open_claude_tools
                            .iter()
                            .position(|(id, _)| id == eid)
                            .map(|idx| state.open_claude_tools.remove(idx))
                    } else {
                        state.open_claude_tools.pop()
                    };
                    let call_id = explicit_id
                        .map(ToString::to_string)
                        .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                        .unwrap_or_else(|| "ext_tool".to_string());
                    let name = data["toolName"]
                        .as_str()
                        .map(ToString::to_string)
                        .or_else(|| matched.map(|(_, n)| n))
                        .unwrap_or_else(|| "tool".to_string());
                    let is_error = data["success"].as_bool() == Some(false)
                        || data["is_error"].as_bool() == Some(true)
                        || data.get("error").is_some_and(|e| !e.is_null());
                    let output = extract_tool_output_text(
                        data.get("result")
                            .or_else(|| data.get("output"))
                            .or_else(|| data.get("error")),
                    );
                    events.push(ExternalAgentStreamEvent::ToolFinished {
                        cancelled: false,
                        call_id,
                        name,
                        output,
                        is_error,
                    });
                }
                "assistant.message_delta" | "text" => {
                    if let Some(t) = v
                        .pointer("/data/deltaContent")
                        .and_then(Value::as_str)
                        .or_else(|| v["delta"].as_str())
                        .or_else(|| v["text"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                    }
                }
                "assistant.message" => {
                    if let Some(t) = v
                        .pointer("/data/content")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::FinalFallback(t.to_string()));
                    }
                }
                "complete" | "session.idle" => {
                    if let Some(u_val) = v.get("usage").or_else(|| v.pointer("/data/usage")) {
                        if let Some(usage) = parse_usage_object(
                            u_val,
                            &["input_tokens", "inputTokens"],
                            &["output_tokens", "outputTokens"],
                            &["cache_read_tokens", "cacheReadTokens"],
                            &["cache_write_tokens", "cacheWriteTokens"],
                            &["reasoning_tokens", "reasoningTokens"],
                        ) {
                            events.push(ExternalAgentStreamEvent::Usage(usage));
                        }
                    }
                }
                _ => {
                    parse_claude_compatible_stream_json(&v, state, &mut events, label);
                }
            }
        }
    }
    events
}

fn parse_claude_compatible_stream_json(
    v: &Value,
    state: &mut ExternalStreamState,
    events: &mut Vec<ExternalAgentStreamEvent>,
    label: &str,
) {
    if let Some(sid) = v["session_id"]
        .as_str()
        .or_else(|| v["sessionId"].as_str())
        .filter(|s| !s.is_empty())
    {
        events.push(ExternalAgentStreamEvent::SessionStarted(sid.to_string()));
    }
    match v["type"].as_str().unwrap_or("") {
        "system" => {
            if let Some(m) = v["model"].as_str().filter(|s| !s.is_empty()) {
                events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
            }
        }
        "stream_event" => {
            let ev = &v["event"];
            match ev["type"].as_str().unwrap_or("") {
                "message_start" => {
                    state.claude_streamed_text_in_msg = false;
                    state.claude_streamed_thinking_in_msg = false;
                    if let Some(m) = ev
                        .pointer("/message/model")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
                    }
                }
                "content_block_start" => {
                    let cb = &ev["content_block"];
                    if cb["type"].as_str() == Some("tool_use") {
                        if let Some(name) = cb["name"].as_str().filter(|s| !s.is_empty()) {
                            let idx = ev["index"].as_u64().unwrap_or(0);
                            let call_id = cb["id"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| {
                                    state.next_synth_tool_seq =
                                        state.next_synth_tool_seq.saturating_add(1);
                                    format!("ext_tool_{}", state.next_synth_tool_seq)
                                });
                            let init_input = cb
                                .get("input")
                                .filter(|val| val.as_object().is_some_and(|o| !o.is_empty()))
                                .map(Value::to_string)
                                .unwrap_or_default();
                            state
                                .claude_partial_tools
                                .insert(idx, (call_id, name.to_string(), init_input));
                        }
                    }
                }
                "content_block_delta" => {
                    let delta = &ev["delta"];
                    match delta["type"].as_str().unwrap_or("") {
                        "text_delta" => {
                            if let Some(t) = delta["text"].as_str().filter(|s| !s.is_empty()) {
                                state.claude_streamed_text_in_msg = true;
                                events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                            }
                        }
                        "thinking_delta" => {
                            if let Some(t) = delta["thinking"].as_str().filter(|s| !s.is_empty()) {
                                state.claude_streamed_thinking_in_msg = true;
                                events.push(ExternalAgentStreamEvent::ReasoningDelta(t.to_string()));
                            }
                        }
                        "input_json_delta" => {
                            if let Some(part) = delta["partial_json"].as_str() {
                                let idx = ev["index"].as_u64().unwrap_or(0);
                                if let Some(entry) = state.claude_partial_tools.get_mut(&idx) {
                                    entry.2.push_str(part);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "content_block_stop" => {
                    let idx = ev["index"].as_u64().unwrap_or(0);
                    if let Some((call_id, name, raw_json)) = state.claude_partial_tools.remove(&idx)
                    {
                        if state.claude_emitted_tool_ids.insert(call_id.clone()) {
                            let arguments = if raw_json.trim().is_empty() {
                                json!({})
                            } else {
                                serde_json::from_str::<Value>(raw_json.trim())
                                    .unwrap_or_else(|_| json!({ "raw": raw_json }))
                            };
                            state.open_claude_tools.push((call_id.clone(), name.clone()));
                            events.push(ExternalAgentStreamEvent::ToolStarted {
                                call_id,
                                name,
                                arguments,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        "assistant" => {
            if let Some(m) = v
                .pointer("/message/model")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::ModelReported(m.to_string()));
            }
            if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    match block["type"].as_str().unwrap_or("") {
                        "thinking" => {
                            if !state.claude_streamed_thinking_in_msg {
                                if let Some(t) = block["thinking"].as_str().filter(|s| !s.is_empty())
                                {
                                    events.push(ExternalAgentStreamEvent::ReasoningDelta(
                                        t.to_string(),
                                    ));
                                }
                            }
                        }
                        "text" => {
                            if !state.claude_streamed_text_in_msg {
                                if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                                    events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
                                }
                            }
                        }
                        "tool_use" => {
                            if let Some(name) = block["name"].as_str().filter(|s| !s.is_empty()) {
                                let call_id = block["id"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(ToString::to_string)
                                    .unwrap_or_else(|| {
                                        state.next_synth_tool_seq =
                                            state.next_synth_tool_seq.saturating_add(1);
                                        format!("ext_tool_{}", state.next_synth_tool_seq)
                                    });
                                if state.claude_emitted_tool_ids.insert(call_id.clone()) {
                                    let arguments = parse_tool_args_value(block.get("input"));
                                    state
                                        .open_claude_tools
                                        .push((call_id.clone(), name.to_string()));
                                    events.push(ExternalAgentStreamEvent::ToolStarted {
                                        call_id,
                                        name: name.to_string(),
                                        arguments,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            state.claude_streamed_text_in_msg = false;
            state.claude_streamed_thinking_in_msg = false;
        }
        "user" => {
            if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block["type"].as_str() == Some("tool_result") {
                        let explicit_id = block["tool_use_id"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let matched = if let Some(eid) = explicit_id {
                            state
                                .open_claude_tools
                                .iter()
                                .position(|(id, _)| id == eid)
                                .map(|idx| state.open_claude_tools.remove(idx))
                        } else {
                            state.open_claude_tools.pop()
                        };
                        let call_id = explicit_id
                            .map(ToString::to_string)
                            .or_else(|| matched.as_ref().map(|(id, _)| id.clone()))
                            .unwrap_or_else(|| "ext_tool".to_string());
                        let name = matched
                            .map(|(_, n)| n)
                            .unwrap_or_else(|| "tool".to_string());
                        let output = extract_tool_output_text(block.get("content"));
                        let is_error = block["is_error"].as_bool().unwrap_or(false);
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id,
                            name,
                            output,
                            is_error,
                        });
                    }
                }
            }
        }
        "result" => {
            state.turn_finished = true;
            let failed = v["is_error"].as_bool() == Some(true);
            if let Some(u_val) = v.get("usage").or_else(|| v.pointer("/message/usage")) {
                if let Some(usage) = parse_usage_object(
                    u_val,
                    &["input_tokens", "inputTokens"],
                    &["output_tokens", "outputTokens"],
                    &["cache_read_input_tokens", "cache_read_tokens"],
                    &["cache_creation_input_tokens", "cache_write_tokens"],
                    &["reasoning_tokens"],
                ) {
                    events.push(ExternalAgentStreamEvent::Usage(usage));
                }
            }
            if failed {
                let msg = v["result"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{label} execution failed"));
                events.push(ExternalAgentStreamEvent::Error(msg));
            } else if let Some(res) = v["result"].as_str().filter(|s| !s.is_empty()) {
                events.push(ExternalAgentStreamEvent::FinalFallback(res.to_string()));
            }
        }
        "error" => {
            for (open_id, open_name) in state.open_claude_tools.drain(..) {
                events.push(ExternalAgentStreamEvent::ToolFinished {
                    cancelled: false,
                    call_id: open_id,
                    name: open_name,
                    output: String::new(),
                    is_error: true,
                });
            }
            let msg = v
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| v["message"].as_str())
                .or_else(|| v["error"].as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{label} execution failed"));
            events.push(ExternalAgentStreamEvent::Error(msg));
        }
        _ => {}
    }
}

fn sanitize_reasoning_effort(reasoning_effort: Option<&str>) -> Option<&str> {
    reasoning_effort.map(str::trim).filter(|s| {
        !s.is_empty()
            && s.len() <= 32
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && !s.eq_ignore_ascii_case("default")
            && !s.eq_ignore_ascii_case("auto")
            && !s.eq_ignore_ascii_case("automatic")
            && !s.eq_ignore_ascii_case("none")
    })
}

fn push_flag_opt(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value {
        args.push(flag.into());
        args.push(v.into());
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExternalTurnPolicy {
    pub permission_profile: nola_types::PermissionProfile,
    pub plan_mode: bool,
}

impl Default for ExternalTurnPolicy {
    fn default() -> Self {
        Self {
            permission_profile: nola_types::PermissionProfile::WorkspaceAuto,
            plan_mode: false,
        }
    }
}

impl ExternalTurnPolicy {
    fn allows_auto_approve(self) -> bool {
        !self.plan_mode && self.permission_profile != nola_types::PermissionProfile::Cautious
    }
}

pub(crate) fn build_external_agent_args(
    agent: ExternalAgentId,
    prompt: &str,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    turn_policy: ExternalTurnPolicy,
) -> Vec<String> {
    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_effort = sanitize_reasoning_effort(reasoning_effort);
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());
    let auto_approve = turn_policy.allows_auto_approve();

    let mut args: Vec<String> = Vec::new();
    match agent {
        ExternalAgentId::Codex => {
            args.push("exec".into());
            if clean_session.is_some() {
                args.push("resume".into());
            }
            args.extend(["--json", "--skip-git-repo-check"].map(String::from));
            if turn_policy.plan_mode && clean_session.is_none() {
                args.extend(["--sandbox".into(), "read-only".into()]);
            }
            push_flag_opt(&mut args, "--model", clean_model);
            if let Some(effort) = clean_effort {
                args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
            }
            args.push("--".into());
            args.extend(clean_session.map(String::from));
            args.push(prompt.into());
        }
        ExternalAgentId::ClaudeCode => {
            args.extend(
                ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
                    .map(String::from),
            );
            if turn_policy.plan_mode {
                args.extend(["--permission-mode".into(), "plan".into()]);
            }
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--effort", clean_effort);
            push_flag_opt(&mut args, "--resume", clean_session);
            // Always terminate options with `--` so variadic flags (`--mcp-config`, `--allowedTools`)
            // never consume the trailing prompt as an option value.
            args.push("--".into());
            args.push(prompt.into());
        }
        ExternalAgentId::Antigravity => {
            args.extend(["--output-format", "stream-json"].map(String::from));
            if turn_policy.plan_mode {
                args.extend(["--mode".into(), "plan".into()]);
            }
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--effort", clean_effort);
            push_flag_opt(&mut args, "--resume", clean_session);
            args.extend(["-p".into(), prompt.into()]);
        }
        ExternalAgentId::OpenCode => {
            args.extend(["run", "--format", "json"].map(String::from));
            if let Some(m) = clean_model {
                let model_arg = match clean_effort {
                    Some(eff) if !m.contains('#') => format!("{m}#{eff}"),
                    _ => m.into(),
                };
                args.extend(["--model".into(), model_arg]);
            }
            if clean_effort.is_some() {
                args.push("--thinking".into());
            }
            push_flag_opt(&mut args, "--session", clean_session);
            args.push("--".into());
            args.push(prompt.into());
        }
        ExternalAgentId::Dsh => {
            args.extend(["--profile", "headless", "--json"].map(String::from));
            if auto_approve {
                args.extend(["--approval-policy".into(), "never".into()]);
            }
            push_flag_opt(&mut args, "--session-id", clean_session);
            args.push("--".into());
            args.push(prompt.into());
        }
        ExternalAgentId::CursorAgent => {
            args.extend(["-p", "--output-format", "stream-json"].map(String::from));
            if auto_approve {
                args.push("--force".into());
            }
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--resume", clean_session);
            args.push("--".into());
            args.push(prompt.into());
        }
        ExternalAgentId::KimiCode => {
            if auto_approve {
                args.push("--yolo".into());
            }
            args.extend(["--output-format", "stream-json"].map(String::from));
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--session", clean_session);
            args.extend(["-p".into(), prompt.into()]);
        }
        ExternalAgentId::QwenCode => {
            args.extend(
                ["--output-format", "stream-json", "--include-partial-messages"].map(String::from),
            );
            if turn_policy.plan_mode {
                args.extend(["--approval-mode".into(), "plan".into()]);
            } else if auto_approve {
                args.extend(["--approval-mode".into(), "yolo".into()]);
            }
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--resume", clean_session);
            args.extend(["-p".into(), prompt.into()]);
        }
        ExternalAgentId::CopilotCli => {
            args.extend(["--output-format", "json"].map(String::from));
            if auto_approve {
                args.push("--allow-all-tools".into());
            }
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--resume", clean_session);
            args.extend(["-p".into(), prompt.into()]);
        }
        ExternalAgentId::Goose => {
            args.extend(["run", "--output-format", "stream-json"].map(String::from));
            if let Some(sid) = clean_session {
                args.extend(["--resume".into(), "--session-id".into(), sid.into()]);
            }
            args.extend(["--text".into(), prompt.into()]);
        }
    }
    args
}

const MAX_EXTERNAL_STDERR_BYTES: usize = 64 * 1024;
const MAX_EXTERNAL_LINE_BYTES: usize = 16 * 1024 * 1024;

fn read_bounded_line<R: std::io::BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            let remaining = max_bytes.saturating_sub(buf.len());
            let copy_len = take.min(remaining);
            if copy_len > 0 {
                buf.extend_from_slice(&available[..copy_len]);
            }
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let len = available.len();
        let remaining = max_bytes.saturating_sub(buf.len());
        let copy_len = len.min(remaining);
        if copy_len > 0 {
            buf.extend_from_slice(&available[..copy_len]);
        }
        reader.consume(len);
        total += len;
    }
}

/// How long output may still arrive after the agent process itself has gone.
const OUTPUT_AFTER_EXIT: Duration = Duration::from_millis(500);
/// How long an agent may take to exit after it closed its output.
const EXIT_AFTER_OUTPUT: Duration = Duration::from_secs(10);
/// How long an agent may stay silent after it reported the end of its turn.
const SILENCE_AFTER_RESULT: Duration = Duration::from_secs(120);

// Output is read on detached threads that nobody joins. A server or watcher the
// agent left running keeps the pipe open, and a join would then never return.

fn spawn_stdout_reader(stdout: std::process::ChildStdout) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut raw = Vec::with_capacity(4096);
        while matches!(read_bounded_line(&mut reader, &mut raw, MAX_EXTERNAL_LINE_BYTES), Ok(n) if n > 0) {
            if tx.send(String::from_utf8_lossy(&raw).into_owned()).is_err() { break; }
        }
    });
    rx
}

struct StderrText {
    bytes: std::sync::Arc<Mutex<Vec<u8>>>,
    closed: std::sync::mpsc::Receiver<()>,
}

impl StderrText {
    fn read(stderr: Option<std::process::ChildStderr>) -> Self {
        use std::io::Read;
        let (tx, closed) = std::sync::mpsc::channel();
        let bytes = std::sync::Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = stderr {
            let bytes = std::sync::Arc::clone(&bytes);
            std::thread::spawn(move || {
                let _closed = tx;
                let mut chunk = [0u8; 4096];
                // Keep draining past the limit, so the agent never blocks on a full pipe.
                while let Ok(n) = stderr.read(&mut chunk) {
                    if n == 0 { break; }
                    let mut kept = bytes.lock().unwrap_or_else(|e| e.into_inner());
                    kept.extend_from_slice(&chunk[..n]);
                    // The reason for a failure is at the end.
                    if kept.len() > 2 * MAX_EXTERNAL_STDERR_BYTES { let cut = kept.len() - MAX_EXTERNAL_STDERR_BYTES; kept.drain(..cut); }
                }
            });
        }
        Self { bytes, closed }
    }

    fn finish(&self) -> String {
        let _ = self.closed.recv_timeout(OUTPUT_AFTER_EXIT);
        String::from_utf8_lossy(&self.bytes.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

/// The part of an agent's error output worth showing: how it starts and how it ends.
fn error_excerpt(stderr: &str) -> String {
    let text = stderr.trim();
    let count = text.chars().count();
    if count <= 480 { return text.to_owned(); }
    let head: String = text.chars().take(160).collect();
    let tail: String = text.chars().skip(count - 300).collect();
    format!("{} … {}", head.trim_end(), tail.trim_start())
}

/// Remembers a running agent next to the database. When Nola is killed, the agent
/// goes on working in the folder, and the next start has to know which one to stop.
struct AgentProcessRecord(PathBuf);

impl AgentProcessRecord {
    fn folder(database: &Path) -> Option<PathBuf> { Some(database.parent()?.join("running-agents")) }

    fn keep(database: Option<&Path>, pid: u32) -> Option<Self> {
        let folder = Self::folder(database?)?;
        std::fs::create_dir_all(&folder).ok()?;
        let (host, file) = (std::process::id(), folder.join(format!("{pid}.json")));
        let record = json!({
            "host_worker_pid": host, "host_worker_birth": crate::daemon::host_worker_birth(host),
            "agent_pid": pid, "agent_birth": crate::daemon::host_worker_birth(pid),
        });
        std::fs::write(&file, record.to_string()).ok()?;
        Some(Self(file))
    }
}

impl Drop for AgentProcessRecord {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
}

/// Stop the agents of a Nola process that no longer exists.
pub(crate) fn stop_orphaned_agents(database: Option<&Path>) {
    let Some(files) = database.and_then(AgentProcessRecord::folder).and_then(|folder| std::fs::read_dir(folder).ok()) else { return };
    for file in files.flatten().map(|entry| entry.path()) {
        let Some(record) = std::fs::read_to_string(&file).ok().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()) else { continue };
        if crate::daemon::host_worker_alive(&record) != Some(false) { continue; }
        let _ = std::fs::remove_file(&file);
        // Only the very process that was started: its number can belong to another program by now.
        #[cfg(unix)]
        if let (Some(pid), Some(birth)) = (record["agent_pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid > 1), record["agent_birth"].as_u64()) {
            let same = move || crate::daemon::host_worker_birth(pid) == Some(birth);
            if !same() { continue; }
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGTERM); }
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                if same() { unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL); } }
            });
        }
    }
}

struct ChildThreadsGuard {
    _record: Option<AgentProcessRecord>,
    child_pid: u32,
    reaped: std::sync::Arc<Mutex<bool>>,
    finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ChildThreadsGuard {
    fn drop(&mut self) {
        self.finished
            .store(true, std::sync::atomic::Ordering::Release);
        // An early return or a panic must not leave the agent running.
        let never_reaped = std::sync::atomic::AtomicBool::new(false);
        signal_child_process_group_if_unreaped(self.child_pid, &self.reaped, Some(&never_reaped));
        if let Some(h) = self.watcher.take() {
            let _ = h.join();
        }
    }
}

fn signal_child_process_group_if_unreaped(
    child_pid: u32,
    reaped: &Mutex<bool>,
    escalate_with: Option<&std::sync::atomic::AtomicBool>,
) {
    #[cfg(unix)]
    {
        let pgid = child_pid as libc::pid_t;
        if pgid <= 0 {
            return;
        }
        {
            let guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
            if *guard {
                return;
            }
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
        }
        if let Some(finished) = escalate_with {
            for _ in 0..10 {
                if finished.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !finished.load(std::sync::atomic::Ordering::Acquire) {
                let guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
                if !*guard && !finished.load(std::sync::atomic::Ordering::Acquire) {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = escalate_with;
        let guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
        if !*guard {
            let mut kill_cmd = std::process::Command::new("taskkill");
            nola_modules::local_models_plugins::hide_console_window(&mut kill_cmd);
            let _ = kill_cmd
                .args(["/T", "/F", "/PID", &child_pid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (child_pid, reaped, escalate_with);
}

fn spawn_cancel_watcher(
    child_pid: u32,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    finished: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    reaped: &std::sync::Arc<Mutex<bool>>,
) -> std::thread::JoinHandle<()> {
    let cancel_w = std::sync::Arc::clone(cancel);
    let finished_w = std::sync::Arc::clone(finished);
    let reaped_w = std::sync::Arc::clone(reaped);
    std::thread::spawn(move || {
        while !finished_w.load(std::sync::atomic::Ordering::Acquire) {
            if cancel_w.load(std::sync::atomic::Ordering::Acquire) {
                signal_child_process_group_if_unreaped(child_pid, &reaped_w, Some(&finished_w));
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    })
}

enum CodexAppServerAttempt {
    Completed(Result<ExternalAgentRunResult, String>),
    FallbackToExec,
}

fn run_codex_app_server_turn<F>(
    bin_path: &Path,
    prompt: &str,
    workspace: &Path,
    db_path: Option<&Path>,
    conversation_id: Option<&str>,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    turn_policy: ExternalTurnPolicy,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_event: &mut F,
) -> CodexAppServerAttempt
where
    F: FnMut(ExternalAgentStreamEvent),
{
    use std::io::Write;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_effort = sanitize_reasoning_effort(reasoning_effort);
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = build_windows_safe_command(bin_path);
    apply_provider_execution_env("codex", &mut cmd);
    if enable_mcp_bridge {
        if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.env("NOLA_MCP_CONVERSATION_ID", cid);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut app_server_args = vec!["app-server".to_string()];
    let profile = cached_agent_profile("codex");
    if !profile.extra_args.is_empty() {
        let mut idx = 0usize;
        let mut compatible = true;
        while idx < profile.extra_args.len() {
            let arg = profile.extra_args[idx].as_str();
            if matches!(arg, "-c" | "--config" | "--enable" | "--disable") {
                if idx + 1 < profile.extra_args.len() {
                    idx += 2;
                } else {
                    compatible = false;
                    break;
                }
            } else if arg.starts_with("--config=")
                || arg.starts_with("--enable=")
                || arg.starts_with("--disable=")
            {
                idx += 1;
            } else {
                compatible = false;
                break;
            }
        }
        if !compatible {
            return CodexAppServerAttempt::FallbackToExec;
        }
        app_server_args.extend(profile.extra_args.iter().cloned());
    }
    if enable_mcp_bridge {
        if let Some((nola_exe_str, mcp_args)) =
            resolve_nola_mcp_bridge_command(workspace, db_path)
        {
            let args_toml = mcp_args
                .iter()
                .map(|a| toml_quote(a))
                .collect::<Vec<_>>()
                .join(", ");
            app_server_args.push("-c".to_string());
            app_server_args.push(format!(
                "mcp_servers.nola.command={}",
                toml_quote(&nola_exe_str)
            ));
            app_server_args.push("-c".to_string());
            app_server_args.push(format!("mcp_servers.nola.args=[{args_toml}]"));
        }
    }
    let Ok(mut child) = cmd
        .current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(&app_server_args)
        .spawn()
    else {
        return CodexAppServerAttempt::FallbackToExec;
    };

    let child_pid = child.id();
    let Some(mut stdin) = child.stdin.take() else {
        terminate_child_process_group(child_pid, &mut child, true);
        return CodexAppServerAttempt::FallbackToExec;
    };
    let Some(stdout) = child.stdout.take() else {
        terminate_child_process_group(child_pid, &mut child, true);
        return CodexAppServerAttempt::FallbackToExec;
    };

    let finished = Arc::new(AtomicBool::new(false));
    let reaped = Arc::new(Mutex::new(false));
    let watcher = spawn_cancel_watcher(child_pid, cancel, &finished, &reaped);
    let stderr = StderrText::read(child.stderr.take());
    let line_rx = spawn_stdout_reader(stdout);

    let mut cleanup = ChildThreadsGuard {
        _record: AgentProcessRecord::keep(db_path, child_pid),
        child_pid,
        reaped: Arc::clone(&reaped),
        finished: Arc::clone(&finished),
        watcher: Some(watcher),
    };

    let shutdown_child = |child: &mut std::process::Child, reaped: &Mutex<bool>| {
        let already_reaped = {
            let mut guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
            if *guard {
                true
            } else if matches!(child.try_wait(), Ok(Some(_))) {
                *guard = true;
                true
            } else {
                false
            }
        };
        if !already_reaped {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(300) {
                let mut guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(child.try_wait(), Ok(Some(_))) {
                    *guard = true;
                    return;
                }
                drop(guard);
                std::thread::sleep(Duration::from_millis(15));
            }
            let mut guard = reaped.lock().unwrap_or_else(|e| e.into_inner());
            if !*guard {
                terminate_child_process_group(child_pid, child, true);
                *guard = true;
            }
        }
    };

    let send_rpc = |stdin: &mut std::process::ChildStdin, payload: &Value| -> bool {
        let Ok(line) = serde_json::to_string(payload) else {
            return false;
        };
        writeln!(stdin, "{line}").is_ok() && stdin.flush().is_ok()
    };

    let parse_codex_app_server_usage = |u_val: &Value| {
        parse_usage_object(
            u_val,
            &["inputTokens", "input_tokens"],
            &["outputTokens", "output_tokens"],
            &["cachedInputTokens", "cached_input_tokens", "cache_read_tokens"],
            &["cacheWriteInputTokens", "cache_write_tokens"],
            &["reasoningOutputTokens", "reasoning_output_tokens"],
        )
    };

    let token_usage_saturating_sub =
        |lhs: &nola_types::TokenUsage, rhs: &nola_types::TokenUsage| -> nola_types::TokenUsage {
            let input_tokens = lhs.input_tokens.saturating_sub(rhs.input_tokens);
            let output_tokens = lhs.output_tokens.saturating_sub(rhs.output_tokens);
            let cache_read_tokens = lhs.cache_read_tokens.saturating_sub(rhs.cache_read_tokens);
            let cache_write_tokens = lhs.cache_write_tokens.saturating_sub(rhs.cache_write_tokens);
            let reasoning_tokens = lhs.reasoning_tokens.saturating_sub(rhs.reasoning_tokens);
            let usage_reported = input_tokens > 0
                || output_tokens > 0
                || cache_read_tokens > 0
                || cache_write_tokens > 0
                || reasoning_tokens > 0;
            nola_types::TokenUsage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                reasoning_tokens,
                usage_reported,
            }
        };

    const CODEX_APP_SERVER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
    let handshake_deadline = Instant::now() + CODEX_APP_SERVER_HANDSHAKE_TIMEOUT;
    enum HandshakeLine {
        Line(String),
        Cancelled,
        Failed,
    }
    let recv_handshake_line =
        |rx: &std::sync::mpsc::Receiver<String>, deadline: Instant| -> HandshakeLine {
            loop {
                if cancel.load(Ordering::Acquire) {
                    return HandshakeLine::Cancelled;
                }
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return HandshakeLine::Failed;
                };
                match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                    Ok(line) => return HandshakeLine::Line(line),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if Instant::now() >= deadline {
                            return HandshakeLine::Failed;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        return HandshakeLine::Failed;
                    }
                }
            }
        };

    // 1. Handshake: initialize -> initialized
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "clientInfo": {
                "name": "nola",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    });
    if !send_rpc(&mut stdin, &init_req) {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::FallbackToExec;
    }

    let mut init_ok = false;
    loop {
        match recv_handshake_line(&line_rx, handshake_deadline) {
            HandshakeLine::Cancelled => {
                drop(stdin);
                shutdown_child(&mut child, &reaped);
                return CodexAppServerAttempt::Completed(Ok(ExternalAgentRunResult {
                    final_text: String::new(),
                    reported_model: clean_model.map(ToString::to_string),
                    session_id: clean_session.map(ToString::to_string),
                    usage: nola_types::TokenUsage::default(),
                    cancelled: true,
                }));
            }
            HandshakeLine::Failed => break,
            HandshakeLine::Line(line) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if v.get("id") == Some(&json!(1)) {
                    init_ok = v.get("result").is_some() && v.get("error").is_none();
                    break;
                }
            }
        }
    }
    if !init_ok {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::FallbackToExec;
    }
    if !send_rpc(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    ) {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::FallbackToExec;
    }

    // 2. Start or resume thread
    let workspace_str = workspace.to_string_lossy().into_owned();
    let codex_approval_policy = if turn_policy.allows_auto_approve() {
        "never"
    } else {
        "on-request"
    };
    let codex_sandbox = if turn_policy.plan_mode {
        "read-only"
    } else {
        "workspace-write"
    };
    let mut thread_params = json!({
        "cwd": workspace_str,
        "approvalPolicy": codex_approval_policy,
        "sandbox": codex_sandbox,
    });
    if let Some(m) = clean_model {
        thread_params["model"] = json!(m);
    }
    let thread_method = if let Some(sid) = clean_session {
        thread_params["threadId"] = json!(sid);
        "thread/resume"
    } else {
        "thread/start"
    };
    if !send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": thread_method,
            "params": thread_params,
        }),
    ) {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::FallbackToExec;
    }

    let mut thread_id: Option<String> = None;
    let mut reported_model: Option<String> = clean_model.map(ToString::to_string);
    let mut baseline_total_usage: Option<nola_types::TokenUsage> = if clean_session.is_none() {
        Some(nola_types::TokenUsage::default())
    } else {
        None
    };
    loop {
        match recv_handshake_line(&line_rx, handshake_deadline) {
            HandshakeLine::Cancelled => {
                drop(stdin);
                shutdown_child(&mut child, &reaped);
                return CodexAppServerAttempt::Completed(Ok(ExternalAgentRunResult {
                    final_text: String::new(),
                    reported_model,
                    session_id: clean_session.map(ToString::to_string),
                    usage: nola_types::TokenUsage::default(),
                    cancelled: true,
                }));
            }
            HandshakeLine::Failed => break,
            HandshakeLine::Line(line) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if v.get("method").and_then(Value::as_str) == Some("thread/tokenUsage/updated") {
                    if let Some(total) = v
                        .pointer("/params/tokenUsage/total")
                        .and_then(parse_codex_app_server_usage)
                    {
                        baseline_total_usage = Some(total);
                    }
                    continue;
                }
                if v.get("id") == Some(&json!(2)) {
                    if v.get("error").is_some() {
                        break;
                    }
                    thread_id = v
                        .pointer("/result/thread/id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    if reported_model.is_none() {
                        reported_model = v
                            .pointer("/result/model")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string);
                    }
                    break;
                }
            }
        }
    }
    let Some(active_thread_id) = thread_id else {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::FallbackToExec;
    };

    // 3. Start turn
    let mut turn_params = json!({
        "threadId": active_thread_id,
        "input": [{ "type": "text", "text": prompt }],
        "cwd": workspace.to_string_lossy(),
        "approvalPolicy": codex_approval_policy,
    });
    if let Some(m) = clean_model {
        turn_params["model"] = json!(m);
    }
    if let Some(eff) = clean_effort {
        turn_params["effort"] = json!(eff);
    }
    if !send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "turn/start",
            "params": turn_params,
        }),
    ) {
        drop(stdin);
        shutdown_child(&mut child, &reaped);
        return CodexAppServerAttempt::Completed(Err(
            "codex app-server exited before completing turn".to_string(),
        ));
    }

    let mut acc_text = String::new();
    let mut session_id: Option<String> = Some(active_thread_id.clone());
    let mut session_emitted = false;
    let mut acc_usage = nola_types::TokenUsage::default();
    let mut stream_error: Option<String> = None;
    let mut stream_state = ExternalStreamState::default();
    let mut turn_started = false;
    let mut turn_completed = false;

    loop {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let line = match line_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if v.get("id") == Some(&json!(3)) {
            if let Some(err) = v.get("error") {
                if !turn_started && acc_text.is_empty()
                    && matches!(err["code"].as_i64(), Some(-32600 | -32601 | -32602))
                {
                    drop(stdin);
                    shutdown_child(&mut child, &reaped);
                    return CodexAppServerAttempt::FallbackToExec;
                }
                let msg = err["message"]
                    .as_str()
                    .unwrap_or("Codex turn/start failed");
                stream_error = Some(msg.to_string());
                break;
            }
            turn_started = true;
            if !session_emitted {
                session_emitted = true;
                on_event(ExternalAgentStreamEvent::SessionStarted(
                    active_thread_id.clone(),
                ));
            }
            if let Some(ref m) = reported_model {
                on_event(ExternalAgentStreamEvent::ModelReported(m.clone()));
            }
            continue;
        }

        // Safely reply to server-initiated JSON-RPC requests so it never deadlocks.
        // Auto-approve `nola` MCP bridge tool calls when the bridge is enabled.
        if let (Some(req_id), Some(req_method)) =
            (v.get("id"), v.get("method").and_then(Value::as_str))
        {
            let req_params = v.get("params").unwrap_or(&Value::Null);
            let is_nola_mcp_approval = enable_mcp_bridge
                && req_method.to_ascii_lowercase().contains("approval")
                && (req_params["server"].as_str() == Some("nola")
                    || req_params["serverName"].as_str() == Some("nola")
                    || req_params.pointer("/item/server").and_then(Value::as_str) == Some("nola"));
            let result_payload = if is_nola_mcp_approval {
                json!({ "decision": "accept", "approved": true })
            } else {
                json!({ "decision": "decline" })
            };
            let _ = send_rpc(
                &mut stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result_payload
                }),
            );
            continue;
        }

        let Some(method) = v.get("method").and_then(Value::as_str) else {
            continue;
        };
        let params = v.get("params").unwrap_or(&Value::Null);
        let mut events = Vec::new();
        match method {
            "thread/started" => {
                if let Some(tid) = params
                    .pointer("/thread/id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    session_id = Some(tid.to_string());
                    if !session_emitted {
                        session_emitted = true;
                        events.push(ExternalAgentStreamEvent::SessionStarted(
                            tid.to_string(),
                        ));
                    }
                }
            }
            "turn/started" => {
                turn_started = true;
                if !session_emitted {
                    session_emitted = true;
                    events.push(ExternalAgentStreamEvent::SessionStarted(
                        active_thread_id.clone(),
                    ));
                }
            }
            "item/started" => {
                turn_started = true;
                emit_codex_item_started(&mut stream_state, &params["item"], &mut events);
            }
            "item/agentMessage/delta" => {
                turn_started = true;
                if let Some(delta) = params["delta"].as_str().filter(|s| !s.is_empty()) {
                    let item_id = params["itemId"]
                        .as_str()
                        .or_else(|| params["item_id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    emit_codex_delta(&mut stream_state, item_id, delta, false, &mut events);
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                turn_started = true;
                if let Some(delta) = params["delta"].as_str().filter(|s| !s.is_empty()) {
                    let item_id = params["itemId"]
                        .as_str()
                        .or_else(|| params["item_id"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    emit_codex_delta(&mut stream_state, item_id, delta, true, &mut events);
                }
            }
            "item/completed" => {
                let item = &params["item"];
                let item_id = item["id"]
                    .as_str()
                    .or_else(|| params["itemId"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                match item["type"].as_str().unwrap_or("") {
                    "agentMessage" | "agent_message" => {
                        if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                            emit_codex_completed_item(&mut stream_state, item_id, t, false, &mut events);
                        }
                    }
                    "reasoning" => {
                        let text = item["text"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                            .or_else(|| {
                                item["summary"].as_array().map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                            })
                            .unwrap_or_default();
                        if !text.is_empty() {
                            emit_codex_completed_item(&mut stream_state, item_id, &text, true, &mut events);
                        }
                    }
                    _ => {
                        emit_codex_item_completed(&mut stream_state, item, &mut events);
                    }
                }
            }
            "thread/tokenUsage/updated" => {
                let total_usage = params
                    .pointer("/tokenUsage/total")
                    .and_then(parse_codex_app_server_usage);
                let last_usage = params
                    .pointer("/tokenUsage/last")
                    .and_then(parse_codex_app_server_usage);
                if let Some(total) = total_usage {
                    if !turn_started && clean_session.is_some() {
                        baseline_total_usage = Some(total);
                    } else {
                        let baseline = baseline_total_usage.get_or_insert_with(|| {
                            if let Some(ref last) = last_usage {
                                token_usage_saturating_sub(&total, last)
                            } else {
                                total.clone()
                            }
                        });
                        let turn_total = token_usage_saturating_sub(&total, baseline);
                        let delta = token_usage_saturating_sub(&turn_total, &acc_usage);
                        if delta.usage_reported {
                            acc_usage.accumulate(&delta);
                            events.push(ExternalAgentStreamEvent::Usage(delta));
                        }
                    }
                } else if let Some(last) = last_usage {
                    acc_usage.accumulate(&last);
                    events.push(ExternalAgentStreamEvent::Usage(last));
                }
            }
            "turn/completed" => {
                turn_completed = true;
                let status = params
                    .pointer("/turn/status")
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                let failed = status.eq_ignore_ascii_case("failed");
                observe_codex_turn_end(&mut stream_state, &params["turn"], &mut events);
                if failed {
                    let msg = params
                        .pointer("/turn/error/message")
                        .and_then(Value::as_str)
                        .or_else(|| params.pointer("/turn/error").and_then(Value::as_str))
                        .unwrap_or("Codex turn failed");
                    stream_error = Some(msg.to_string());
                    events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                }
            }
            "error" => {
                let will_retry = params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !will_retry {
                    for (open_id, open_name) in stream_state.open_codex_tools.drain(..) {
                        events.push(ExternalAgentStreamEvent::ToolFinished {
                            cancelled: false,
                            call_id: open_id,
                            name: open_name,
                            output: String::new(),
                            is_error: true,
                        });
                    }
                    let msg = params
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .or_else(|| params["message"].as_str())
                        .unwrap_or("Codex app-server error");
                    stream_error = Some(msg.to_string());
                    events.push(ExternalAgentStreamEvent::Error(msg.to_string()));
                }
            }
            _ => {}
        }

        for ev in events {
            if let ExternalAgentStreamEvent::TextDelta(ref t) = ev {
                acc_text.push_str(t);
            }
            on_event(ev);
        }
        if turn_completed {
            break;
        }
    }

    drop(stdin);
    shutdown_child(&mut child, &reaped);
    finished.store(true, Ordering::Release);
    if let Some(h) = cleanup.watcher.take() {
        let _ = h.join();
    }

    let was_cancelled = stream_state.interrupted || cancel.load(Ordering::Acquire);
    // The turn/start request was sent. A closed pipe is not a refusal and
    // cannot authorize another invocation of the same command through exec.
    if !was_cancelled {
        if let Some(err) = stream_error {
            return CodexAppServerAttempt::Completed(Err(err));
        }
        if !turn_completed {
            let detail = error_excerpt(&stderr.finish());
            return CodexAppServerAttempt::Completed(Err(if detail.is_empty() {
                "codex app-server exited before completing turn".to_string()
            } else {
                format!("codex failed: {detail}")
            }));
        }
    }

    CodexAppServerAttempt::Completed(Ok(ExternalAgentRunResult {
        final_text: acc_text,
        reported_model,
        session_id,
        usage: acc_usage,
        cancelled: was_cancelled,
    }))
}

pub(crate) const PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE: &str =
    "assistant.external_agent.mcp_bridge_enabled";

pub(crate) fn conversation_mcp_bridge_enabled(store: &nola_store::Store, owner: &str) -> bool {
    // The standalone MCP bridge runs without a conversation identity.
    read_external_agent_mcp_bridge_enabled(store)
        && nola_store::conversation_access::bot_capabilities(store, owner).is_ok_and(|c| c.inherits_all())
}

pub(crate) fn read_external_agent_mcp_bridge_enabled(store: &nola_store::Store) -> bool {
    if std::env::var("NOLA_DISABLE_EXTERNAL_MCP_BRIDGE")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return false;
    }
    let read_kv_bool = |key: &str| {
        store.get_kv(key).ok().flatten().and_then(|raw| {
            nola_store::db::unwrap_product_setting_value(&raw)
                .and_then(|v| v.as_bool().or_else(|| v.get("value").and_then(Value::as_bool)))
        })
    };
    let settings = store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    read_kv_bool(&format!("product_setting:{PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE}"))
        .or_else(|| {
            settings
                .get("external_agent_mcp_bridge_enabled")
                .and_then(Value::as_bool)
        })
        .or_else(|| read_kv_bool(PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE))
        .unwrap_or(true)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_external_agent_turn<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    db_path: Option<&std::path::Path>,
    conversation_id: Option<&str>,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    turn_policy: ExternalTurnPolicy,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut on_event: F,
) -> Result<ExternalAgentRunResult, String>
where
    F: FnMut(ExternalAgentStreamEvent),
{
    let external_model = turn_model(backend, external_model);
    let external_model = external_model.as_deref();
    let default_effort = ExternalAgentId::parse(backend)
        .and_then(|agent| cached_agent_profile(agent.as_str()).default_reasoning_effort);
    let reasoning_effort = reasoning_effort.or(default_effort.as_deref());
    let can_retry_opencode_variant = matches!(
        ExternalAgentId::parse(backend),
        Some(ExternalAgentId::OpenCode)
    ) && reasoning_effort
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());

    if !can_retry_opencode_variant {
        return run_external_agent_turn_once(
            backend,
            prompt,
            workspace,
            db_path,
            conversation_id,
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
            turn_policy,
            cancel,
            &mut on_event,
        );
    }

    let mut deferred_session: Option<String> = None;
    let mut produced_text = false;
    let first = {
        let mut guarded_on_event = |ev: ExternalAgentStreamEvent| match ev {
            ExternalAgentStreamEvent::SessionStarted(sid) if !produced_text => {
                deferred_session = Some(sid);
            }
            ExternalAgentStreamEvent::TextDelta(_) | ExternalAgentStreamEvent::FinalFallback(_) => {
                produced_text = true;
                if let Some(sid) = deferred_session.take() {
                    on_event(ExternalAgentStreamEvent::SessionStarted(sid));
                }
                on_event(ev);
            }
            other => on_event(other),
        };
        run_external_agent_turn_once(
            backend,
            prompt,
            workspace,
            db_path,
            conversation_id,
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
            turn_policy,
            cancel,
            &mut guarded_on_event,
        )
    };
    if let Err(ref err) = first {
        if !produced_text
            && !cancel.load(std::sync::atomic::Ordering::Acquire)
            && err.to_ascii_lowercase().contains("variant unavailable")
        {
            return run_external_agent_turn_once(
                backend,
                prompt,
                workspace,
                db_path,
                conversation_id,
                external_model,
                None,
                external_session_id,
                enable_mcp_bridge,
                turn_policy,
                cancel,
                &mut on_event,
            );
        }
    } else if let Some(sid) = deferred_session.take() {
        on_event(ExternalAgentStreamEvent::SessionStarted(sid));
    }
    first
}

struct TempMcpConfigGuard {
    path: PathBuf,
}

impl Drop for TempMcpConfigGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn toml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\\\"")))
}

fn resolve_nola_mcp_bridge_command(
    workspace: &Path,
    db_path: Option<&Path>,
) -> Option<(String, Vec<String>)> {
    if std::env::var("NOLA_DISABLE_EXTERNAL_MCP_BRIDGE")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return None;
    }
    let nola_exe = std::env::var("NOLA_CLI_BIN")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::current_exe().ok().and_then(|p| {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if stem.eq_ignore_ascii_case("nola") || stem.eq_ignore_ascii_case("nola-runtime") {
                    Some(p)
                } else {
                    // When hosted inside Nola.app/Contents/MacOS/Nola via FFI,
                    // prefer the bundled sibling `nola-runtime` binary over any stale PATH `nola`.
                    p.parent()
                        .map(|dir| dir.join("nola-runtime"))
                        .filter(|sib| sib.is_file())
                }
            })
        })
        .or_else(|| find_binary_on_path("nola"))?;
    let nola_exe_str = nola_exe.to_string_lossy().to_string();
    let ws_str = workspace.to_string_lossy().to_string();
    let db_str = db_path
        .map(|p| p.to_string_lossy().trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("NOLA_DB_PATH")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let mut mcp_args: Vec<String> = Vec::new();
    if let Some(ref db) = db_str {
        mcp_args.push("--db".to_string());
        mcp_args.push(db.clone());
    }
    mcp_args.push("--project".to_string());
    mcp_args.push(ws_str);
    mcp_args.push("mcp-serve".to_string());
    Some((nola_exe_str, mcp_args))
}

/// Attach Nola's local stdio MCP bridge (`nola mcp-serve`) to an external CLI command
/// so external agents (Claude Code, Codex, OpenCode) can invoke Nola's native product
/// tools (automations, long-term memory, data sources, goals, messaging, skills) while
/// staying strictly isolated in their own CLI runtime.
#[allow(clippy::too_many_arguments)]
fn attach_nola_mcp_bridge(
    agent: ExternalAgentId,
    bin_path: &Path,
    workspace: &Path,
    db_path: Option<&Path>,
    conversation_id: Option<&str>,
    turn_policy: ExternalTurnPolicy,
    cmd: &mut std::process::Command,
    args: &mut Vec<String>,
) -> Option<TempMcpConfigGuard> {
    let (nola_exe_str, mcp_args) = resolve_nola_mcp_bridge_command(workspace, db_path)?;
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("NOLA_MCP_CONVERSATION_ID", cid);
    }

    match agent {
        ExternalAgentId::ClaudeCode => {
            let cfg = json!({
                "mcpServers": {
                    "nola": {
                        "command": nola_exe_str,
                        "args": mcp_args,
                    }
                }
            });
            let temp_path = std::env::temp_dir()
                .join(format!("nola-mcp-bridge-{}.json", nola_types::new_id()));
            if std::fs::write(&temp_path, cfg.to_string()).is_ok() {
                // Insert `--mcp-config <path>` (and `--allowedTools mcp__nola__*` in headless mode)
                // strictly before `--` so Commander.js variadic flags never consume the prompt.
                let insert_at = args
                    .iter()
                    .position(|a| a == "--")
                    .unwrap_or_else(|| args.len().saturating_sub(1));
                let mut bridge_flags = vec![
                    "--mcp-config".to_string(),
                    temp_path.to_string_lossy().to_string(),
                ];
                if !args.iter().any(|a| a == "--dangerously-skip-permissions") {
                    bridge_flags.push("--allowedTools".to_string());
                    bridge_flags.push("mcp__nola__*".to_string());
                }
                for (offset, flag) in bridge_flags.into_iter().enumerate() {
                    args.insert(insert_at + offset, flag);
                }
                return Some(TempMcpConfigGuard { path: temp_path });
            }
            None
        }
        ExternalAgentId::Codex => {
            let args_toml = mcp_args
                .iter()
                .map(|a| toml_quote(a))
                .collect::<Vec<_>>()
                .join(", ");
            // Insert `-c mcp_servers.nola.*` right after `exec` / `exec resume` (before positional `<session_id>` and `<prompt>`).
            let insert_at = if args.first().map(String::as_str) == Some("exec") {
                if args.get(1).map(String::as_str) == Some("resume") {
                    2
                } else {
                    1
                }
            } else {
                0
            };
            let flags = [
                "-c".to_string(),
                format!("mcp_servers.nola.command={}", toml_quote(&nola_exe_str)),
                "-c".to_string(),
                format!("mcp_servers.nola.args=[{args_toml}]"),
            ];
            for (offset, flag) in flags.into_iter().enumerate() {
                args.insert(insert_at + offset, flag);
            }
            None
        }
        ExternalAgentId::OpenCode => {
            let mut full_cmd = Vec::with_capacity(1 + mcp_args.len());
            full_cmd.push(nola_exe_str);
            full_cmd.extend(mcp_args);
            let cfg = json!({
                "mcp": {
                    "servers": {
                        "nola": {
                            "type": "local",
                            "command": full_cmd
                        }
                    }
                }
            });
            cmd.env("OPENCODE_CONFIG_CONTENT", cfg.to_string());
            // OpenCode v2 attaches to its persistent background service by default,
            // which ignores per-invocation OPENCODE_CONFIG_CONTENT. Guard --standalone
            // because OpenCode v1 lacks the flag.
            if !args.iter().any(|a| a == "--standalone") && opencode_supports_standalone(bin_path) {
                let insert_at = if args.first().map(String::as_str) == Some("run") { 1 } else { 0 };
                args.insert(insert_at, "--standalone".to_string());
            }
            None
        }
        ExternalAgentId::Antigravity => {
            if let Some(home) = effective_command_home(cmd) {
                sync_antigravity_nola_mcp_config(&home, true, Some(&nola_exe_str), &mcp_args);
            }
            if !args.iter().any(|a| a == "--no-server" || a == "--server")
                && agy_supports_no_server(bin_path)
            {
                args.insert(0, "--no-server".to_string());
            }
            None
        }
        ExternalAgentId::CursorAgent => {
            if let Some(home) = effective_command_home(cmd) {
                sync_json_mcp_servers_entry(
                    &home.join(".cursor").join("mcp.json"),
                    true,
                    Some(&nola_exe_str),
                    &mcp_args,
                    &[],
                );
            }
            if turn_policy.allows_auto_approve() && !args.iter().any(|a| a == "--approve-mcps") {
                let insert_at = args
                    .iter()
                    .position(|a| a == "--")
                    .unwrap_or_else(|| args.len().saturating_sub(1));
                args.insert(insert_at, "--approve-mcps".to_string());
            }
            None
        }
        ExternalAgentId::QwenCode => {
            if let Some(home) = effective_command_home(cmd) {
                sync_json_mcp_servers_entry(
                    &home.join(".qwen").join("settings.json"),
                    true,
                    Some(&nola_exe_str),
                    &mcp_args,
                    &[("trust", json!(true))],
                );
            }
            None
        }
        ExternalAgentId::KimiCode => {
            let cfg = json!({
                "mcpServers": {
                    "nola": {
                        "command": nola_exe_str,
                        "args": mcp_args,
                    }
                }
            });
            let temp_path = std::env::temp_dir()
                .join(format!("nola-kimi-mcp-{}.json", nola_types::new_id()));
            if std::fs::write(&temp_path, cfg.to_string()).is_ok() {
                let insert_at = args
                    .iter()
                    .position(|a| a == "-p")
                    .unwrap_or_else(|| args.len().saturating_sub(1));
                args.insert(insert_at, temp_path.to_string_lossy().to_string());
                args.insert(insert_at, "--mcp-config-file".to_string());
                return Some(TempMcpConfigGuard { path: temp_path });
            }
            None
        }
        ExternalAgentId::CopilotCli => {
            let cfg = json!({
                "mcpServers": {
                    "nola": {
                        "type": "stdio",
                        "command": nola_exe_str,
                        "args": mcp_args,
                        "tools": ["*"],
                    }
                }
            });
            let temp_path = std::env::temp_dir()
                .join(format!("nola-copilot-mcp-{}.json", nola_types::new_id()));
            if std::fs::write(&temp_path, cfg.to_string()).is_ok() {
                let insert_at = args
                    .iter()
                    .position(|a| a == "-p")
                    .unwrap_or_else(|| args.len().saturating_sub(1));
                args.insert(insert_at, format!("@{}", temp_path.display()));
                args.insert(insert_at, "--additional-mcp-config".to_string());
                return Some(TempMcpConfigGuard { path: temp_path });
            }
            None
        }
        ExternalAgentId::Goose => {
            let mut parts = Vec::with_capacity(1 + mcp_args.len());
            parts.push(posix_shell_quote_arg(&nola_exe_str));
            for a in &mcp_args {
                parts.push(posix_shell_quote_arg(a));
            }
            let ext_cmd = parts.join(" ");
            let insert_at = if args.first().map(String::as_str) == Some("run") { 1 } else { 0 };
            args.insert(insert_at, ext_cmd);
            args.insert(insert_at, "--with-extension".to_string());
            None
        }
        ExternalAgentId::Dsh => None,
    }
}

fn posix_shell_quote_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    if arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '=' | '@'))
    {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

fn sync_antigravity_nola_mcp_config(
    home: &Path,
    enabled: bool,
    nola_exe_str: Option<&str>,
    mcp_args: &[String],
) {
    sync_json_mcp_servers_entry(
        &home.join(".gemini").join("config").join("mcp_config.json"),
        enabled,
        nola_exe_str,
        mcp_args,
        &[("disabled", json!(false))],
    );
}

fn sync_json_mcp_servers_entry(
    config_path: &Path,
    enabled: bool,
    nola_exe_str: Option<&str>,
    mcp_args: &[String],
    extra_fields: &[(&str, Value)],
) {
    static GLOBAL_MCP_CONFIG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = GLOBAL_MCP_CONFIG_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(config_dir) = config_path.parent() else {
        return;
    };
    let mut root: Value = match std::fs::read_to_string(config_path) {
        Ok(raw) if raw.trim().is_empty() => json!({ "mcpServers": {} }),
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.is_object() => v,
            // Never overwrite non-empty invalid user JSON.
            _ => return,
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !enabled {
                return;
            }
            json!({ "mcpServers": {} })
        }
        Err(_) => return,
    };
    let Some(root_obj) = root.as_object_mut() else {
        return;
    };
    let servers = root_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| json!({}));
    let Some(servers_obj) = servers.as_object_mut() else {
        return;
    };
    if enabled {
        let Some(exe) = nola_exe_str.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let mut desired = json!({
            "command": exe,
            "args": mcp_args,
        });
        if let Some(map) = desired.as_object_mut() {
            for (k, v) in extra_fields {
                map.insert((*k).to_string(), v.clone());
            }
        }
        if servers_obj.get("nola") == Some(&desired) {
            return;
        }
        servers_obj.insert("nola".to_string(), desired);
    } else {
        let is_nola_managed = servers_obj
            .get("nola")
            .and_then(|v| v.get("args"))
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|a| a.as_str() == Some("mcp-serve")));
        if !is_nola_managed {
            return;
        }
        servers_obj.remove("nola");
    }
    if std::fs::create_dir_all(config_dir).is_err() {
        return;
    }
    let Ok(serialized) = serde_json::to_string_pretty(&root) else {
        return;
    };
    let tmp_path = config_dir.join(format!(".nola-mcp.{}.tmp", nola_types::new_id()));
    if std::fs::write(&tmp_path, format!("{serialized}\n")).is_ok() {
        if std::fs::rename(&tmp_path, config_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    }
}

fn effective_command_home(cmd: &std::process::Command) -> Option<PathBuf> {
    cmd.get_envs()
        .filter_map(|(k, v)| (k == "HOME").then_some(v).flatten())
        .last()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from))
        .or_else(home_dir)
}

#[allow(clippy::too_many_arguments)]
fn run_external_agent_turn_once<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    db_path: Option<&std::path::Path>,
    conversation_id: Option<&str>,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    turn_policy: ExternalTurnPolicy,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_event: &mut F,
) -> Result<ExternalAgentRunResult, String>
where
    F: FnMut(ExternalAgentStreamEvent),
{
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let agent = ExternalAgentId::parse(backend)
        .ok_or_else(|| format!("Unsupported external agent backend: {}", backend.trim()))?;
    let spec = agent.spec();
    let normalized = spec.canonical_id;
    let bin_path = resolve_agent_binary(spec)
        .ok_or_else(|| format!("External agent binary for '{normalized}' not found on PATH"))?;

    if agent == ExternalAgentId::Codex {
        if let CodexAppServerAttempt::Completed(result) = run_codex_app_server_turn(
            &bin_path,
            prompt,
            workspace,
            db_path,
            conversation_id,
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
            turn_policy,
            cancel,
            on_event,
        ) {
            return result;
        }
    }

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let mut cmd = build_windows_safe_command(&bin_path);
    apply_provider_execution_env(&normalized, &mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut args = build_external_agent_args(
        agent,
        prompt,
        external_model,
        reasoning_effort,
        external_session_id,
        turn_policy,
    );
    let profile = cached_agent_profile(&normalized);
    if !profile.extra_args.is_empty() {
        let insert_at = args
            .iter()
            .position(|a| a == "--" || a == "-p" || a == "--text")
            .unwrap_or_else(|| args.len().saturating_sub(1));
        for (offset, extra) in profile.extra_args.iter().enumerate() {
            args.insert(insert_at + offset, extra.clone());
        }
    }
    let _mcp_bridge_guard = if enable_mcp_bridge {
        attach_nola_mcp_bridge(
            agent,
            &bin_path,
            workspace,
            db_path,
            conversation_id,
            turn_policy,
            &mut cmd,
            &mut args,
        )
    } else {
        if agent == ExternalAgentId::Antigravity {
            if let Some(home) = effective_command_home(&cmd) {
                sync_antigravity_nola_mcp_config(&home, false, None, &[]);
            }
            if !args.iter().any(|a| a == "--no-server" || a == "--server")
                && agy_supports_no_server(&bin_path)
            {
                args.insert(0, "--no-server".to_string());
            }
        } else if agent == ExternalAgentId::CursorAgent {
            if let Some(home) = effective_command_home(&cmd) {
                sync_json_mcp_servers_entry(&home.join(".cursor").join("mcp.json"), false, None, &[], &[]);
            }
        } else if agent == ExternalAgentId::QwenCode {
            if let Some(home) = effective_command_home(&cmd) {
                sync_json_mcp_servers_entry(&home.join(".qwen").join("settings.json"), false, None, &[], &[]);
            }
        }
        None
    };
    if agent == ExternalAgentId::Goose {
        let goose_mode = if turn_policy.plan_mode {
            "chat"
        } else if turn_policy.allows_auto_approve() {
            "auto"
        } else {
            "approve"
        };
        cmd.env("GOOSE_MODE", goose_mode);
        if let Some(m) = clean_model {
            cmd.env("GOOSE_MODEL", m);
        }
    }
    if agent == ExternalAgentId::OpenCode && turn_policy.allows_auto_approve() {
        let oc_caps = opencode_cli_caps(&bin_path);
        if oc_caps.auto_approve && !args.iter().any(|a| a == "--auto") {
            let insert_at = if args.first().map(String::as_str) == Some("run") { 1 } else { 0 };
            args.insert(insert_at, "--auto".to_string());
        }
    }
    let clean_effort = sanitize_reasoning_effort(reasoning_effort);
    let _dsh_patch_guard = if agent == ExternalAgentId::Dsh {
        let mut yaml = String::new();
        if clean_model.is_some() || clean_effort.is_some() {
            let (provider, model_id) = match clean_model {
                Some(m) => match m.split_once('/') {
                    Some((p, rest)) if !p.trim().is_empty() && !rest.trim().is_empty() => {
                        (p.trim(), rest.trim())
                    }
                    _ => ("deepseek-official", m),
                },
                None => ("deepseek-official", "deepseek-flash"),
            };
            if let (Ok(q_provider), Ok(q_model)) = (
                serde_json::to_string(provider),
                serde_json::to_string(model_id),
            ) {
                yaml.push_str("- id: agent-default-model\n  config:\n");
                yaml.push_str(&format!("    provider: {q_provider}\n"));
                yaml.push_str(&format!("    model: {q_model}\n"));
                if let Some(eff) = clean_effort {
                    if let Ok(q_eff) = serde_json::to_string(eff) {
                        yaml.push_str(&format!("    reasoningEffort: {q_eff}\n"));
                    }
                }
            }
        }
        if enable_mcp_bridge {
            if let Some((nola_exe_str, mcp_args)) =
                resolve_nola_mcp_bridge_command(workspace, db_path)
            {
                if let (Ok(q_exe), Ok(q_args)) = (
                    serde_json::to_string(&nola_exe_str),
                    serde_json::to_string(&mcp_args),
                ) {
                    yaml.push_str(
                        "- insert:\n    - id: nola-mcp-bridge\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        serverName: \"nola\"\n        transport: \"stdio\"\n",
                    );
                    yaml.push_str(&format!("        command: {q_exe}\n"));
                    yaml.push_str(&format!("        args: {q_args}\n"));
                }
            }
        }
        if !yaml.is_empty() {
            let temp_path = std::env::temp_dir()
                .join(format!("nola-dsh-patch-{}.yml", nola_types::new_id()));
            if std::fs::write(&temp_path, yaml).is_ok() {
                let insert_at =
                    if args.first().map(String::as_str) == Some("--profile") && args.len() >= 2 {
                        2
                    } else {
                        0
                    };
                args.insert(insert_at, temp_path.to_string_lossy().to_string());
                args.insert(insert_at, "--patch".to_string());
                Some(TempMcpConfigGuard { path: temp_path })
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    cmd.current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(&args);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start {normalized} ({}): {e}", bin_path.display()))?;
    let child_pid = child.id();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture stdout from {normalized}"))?;
    let stderr = StderrText::read(child.stderr.take());

    let finished = Arc::new(AtomicBool::new(false));
    let reaped = Arc::new(Mutex::new(false));
    let watcher = spawn_cancel_watcher(child_pid, cancel, &finished, &reaped);
    let mut threads_guard = ChildThreadsGuard {
        _record: AgentProcessRecord::keep(db_path, child_pid),
        child_pid,
        reaped: Arc::clone(&reaped),
        finished: Arc::clone(&finished),
        watcher: Some(watcher),
    };
    let exit_status = |child: &mut std::process::Child| -> Result<Option<std::process::ExitStatus>, String> {
        let mut reaped = reaped.lock().unwrap_or_else(|e| e.into_inner());
        let status = child.try_wait().map_err(|e| format!("Failed waiting for {normalized}: {e}"));
        if !matches!(status, Ok(None)) { *reaped = true; }
        status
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
    let mut stream_state = ExternalStreamState::default();

    let lines = spawn_stdout_reader(stdout);
    let mut status = None;
    let mut last_line_at = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) {
            signal_child_process_group_if_unreaped(child_pid, &reaped, Some(&finished));
            break;
        }
        let line = match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if status.is_none() {
                    status = exit_status(&mut child)?;
                    if status.is_some() { last_line_at = Instant::now(); }
                }
                let quiet = last_line_at.elapsed();
                if status.is_some() && quiet >= OUTPUT_AFTER_EXIT || stream_state.turn_finished && quiet >= SILENCE_AFTER_RESULT { break; }
                continue;
            }
        };
        last_line_at = Instant::now();
        stream_state.turn_finished = false;
        let line = line.trim_end_matches(['\r', '\n']);
        for ev in parse_external_stream_line_with_state(&normalized, line, &mut stream_state) {
            match &ev {
                ExternalAgentStreamEvent::TextDelta(t) => acc_text.push_str(t),
                ExternalAgentStreamEvent::ModelReported(m) if reported_model.is_none() => {
                    reported_model = Some(m.clone());
                }
                ExternalAgentStreamEvent::SessionStarted(sid) => session_id = Some(sid.clone()),
                ExternalAgentStreamEvent::Usage(u) => acc_usage.accumulate(u),
                ExternalAgentStreamEvent::FinalFallback(f) => fallback_text = Some(f.clone()),
                ExternalAgentStreamEvent::Error(e) => stream_error = Some(e.clone()),
                ExternalAgentStreamEvent::ModelReported(_)
                | ExternalAgentStreamEvent::ReasoningDelta(_)
                | ExternalAgentStreamEvent::ToolStarted { .. }
                | ExternalAgentStreamEvent::ToolFinished { .. }
                | ExternalAgentStreamEvent::Diagnostic(_) => {}
            }
            on_event(ev);
        }
    }

    let leave_by = Instant::now() + EXIT_AFTER_OUTPUT;
    let mut told_to_exit = false;
    let status = loop {
        if let Some(status) = status { break status; }
        status = exit_status(&mut child)?;
        if status.is_none() {
            if !told_to_exit && Instant::now() >= leave_by {
                told_to_exit = true;
                signal_child_process_group_if_unreaped(child_pid, &reaped, Some(&finished));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    finished.store(true, Ordering::Release);
    if let Some(h) = threads_guard.watcher.take() {
        let _ = h.join();
    }

    let was_cancelled = stream_state.interrupted || cancel.load(Ordering::Acquire);
    let final_text = if !acc_text.trim().is_empty() {
        acc_text
    } else if let Some(fb) = fallback_text {
        if !fb.trim().is_empty() {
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
        // An agent that answered and then had to be told to exit did its work.
        if !status.success() && !(told_to_exit && !final_text.trim().is_empty()) {
            let detail = error_excerpt(&stderr.finish());
            return Err(if detail.is_empty() {
                format!("{normalized} exited with status {status}")
            } else {
                format!("{normalized} failed: {detail}")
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

    let external_backends: Vec<Value> = with_saved_choices(query_usage(None, false))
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
        nola_engine::expert_executor::register_scoped_external_runner(Arc::new(
            |owner, req: nola_engine::expert_executor::ExternalExpertTurnRequest,
             on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta)| {
                let mut acc_reasoning = String::new();
                let (enable_mcp_bridge, db_path, conv_id, turn_policy) = match owner {
                    Some((store, id)) => {
                        hydrate_external_provider_env_policies(store);
                        let cfg = crate::config::load_active_config(store);
                        let resolved =
                            crate::turn_context::resolve_turn_policy(store, &cfg, Some(id), None, None);
                        crate::turn_context::ensure_external_agent_allowed(&resolved)?;
                        let plan_mode =
                            crate::runtime_state::load_conversation_control_state(store, id)
                                .plan_mode;
                        (
                            conversation_mcp_bridge_enabled(store, id),
                            store.database_path().ok().flatten(),
                            Some(id),
                            ExternalTurnPolicy {
                                permission_profile: resolved.effective_permission_profile,
                                plan_mode,
                            },
                        )
                    }
                    // Never inherit another conversation or database's last toggle.
                    None => (false, None, None, ExternalTurnPolicy::default()),
                };
                let res = run_external_agent_turn(
                    &req.backend,
                    &req.prompt,
                    &req.workspace,
                    db_path.as_deref(),
                    conv_id,
                    req.model.as_deref(),
                    req.reasoning_effort.as_deref(),
                    None,
                    enable_mcp_bridge,
                    turn_policy,
                    &req.cancel,
                    |ev| match ev {
                        ExternalAgentStreamEvent::TextDelta(t) => {
                            on_delta(nola_types::ModelStreamDelta::Text(t));
                        }
                        ExternalAgentStreamEvent::ReasoningDelta(r) => {
                            acc_reasoning.push_str(&r);
                            on_delta(nola_types::ModelStreamDelta::Reasoning(r));
                        }
                        ExternalAgentStreamEvent::ToolStarted { name, .. } => {
                            on_delta(nola_types::ModelStreamDelta::HostedToolStarted { name });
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
