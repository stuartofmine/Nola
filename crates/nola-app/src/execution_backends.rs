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

pub(crate) fn opencode_supports_standalone(bin: &Path) -> bool {
    run_command_with_timeout(bin, &["--help"], Duration::from_secs(2))
        .is_some_and(|help| help.split_whitespace().any(|flag| flag == "--standalone"))
}

pub(crate) fn resolve_backend_binary(backend: &str) -> Option<PathBuf> {
    let agent = ExternalAgentId::parse(backend)?;
    resolve_agent_binary(agent.spec())
}

fn resolve_agent_binary(spec: &ExternalAgentSpec) -> Option<PathBuf> {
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
    let mut parts = Vec::with_capacity(SUPPORTED_EXTERNAL_AGENTS.len() + 2);
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        if let Some(key) = spec.binary_env_override {
            let val = std::env::var(key).unwrap_or_default();
            parts.push(format!("{key}={val}"));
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

pub fn hydrate_external_provider_env_policies(store: &nola_store::Store) {
    let map = list_external_provider_env_policies(store);
    if let Ok(mut guard) = provider_env_policy_cache().write() {
        *guard = map;
    }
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
            "capabilities": {
                "supports_permission_bridge": spec.supports_permission_bridge,
                "supports_cancel": spec.supports_cancel,
                "supports_resume": spec.supports_resume
            }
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
    claude_streamed_text_in_msg: bool,
    claude_streamed_thinking_in_msg: bool,
    codex_streamed_text_by_item: std::collections::HashMap<String, String>,
    codex_streamed_reasoning_by_item: std::collections::HashMap<String, String>,
    codex_streamed_item_ids: std::collections::HashSet<String>,
    codex_streamed_reasoning_item_ids: std::collections::HashSet<String>,
    codex_completed_text_items: usize,
    opencode_streamed_part_ids: std::collections::HashSet<String>,
    opencode_streamed_text_by_part: std::collections::HashMap<String, String>,
    opencode_reported_tool_part_ids: std::collections::HashSet<String>,
}

fn resolve_tool_progress_locale() -> &'static str {
    static OS_LOCALE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let raw = OS_LOCALE.get_or_init(|| {
        for key in ["NOLA_LOCALE", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                    return trimmed.to_string();
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(out) = std::process::Command::new("/usr/bin/defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    for line in stdout.lines() {
                        let cleaned = line.trim().trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')');
                        if !cleaned.is_empty() {
                            return cleaned.to_string();
                        }
                    }
                }
            }
        }
        "en".to_string()
    });
    let lower = raw.to_ascii_lowercase().replace('_', "-");
    if lower.starts_with("zh-hant") || lower.starts_with("zh-tw") || lower.starts_with("zh-hk") || lower.starts_with("zh-mo") {
        "zh-Hant"
    } else if lower.starts_with("zh") {
        "zh-Hans"
    } else if lower.starts_with("ja") {
        "ja"
    } else if lower.starts_with("ko") {
        "ko"
    } else if lower.starts_with("de") {
        "de"
    } else if lower.starts_with("es") {
        "es"
    } else if lower.starts_with("fr") {
        "fr"
    } else if lower.starts_with("ru") {
        "ru"
    } else {
        "en"
    }
}

fn localized_tool_verb(verb: &str) -> &'static str {
    let loc = resolve_tool_progress_locale();
    match (verb, loc) {
        ("Running", "zh-Hans") => "正在运行",
        ("Running", "zh-Hant") => "正在執行",
        ("Running", "ja") => "実行中",
        ("Running", "ko") => "실행 중",
        ("Running", "de") => "Ausführen",
        ("Running", "es") => "Ejecutando",
        ("Running", "fr") => "Exécution",
        ("Running", "ru") => "Выполнение",
        ("Running", _) => "Running",
        ("Calling", "zh-Hans") => "正在调用",
        ("Calling", "zh-Hant") => "正在呼叫",
        ("Calling", "ja") => "呼び出し中",
        ("Calling", "ko") => "호출 중",
        ("Calling", "de") => "Aufruf",
        ("Calling", "es") => "Llamando a",
        ("Calling", "fr") => "Appel de",
        ("Calling", "ru") => "Вызов",
        ("Calling", _) => "Calling",
        ("ApplyingFileChanges", "zh-Hans") => "正在应用文件更改",
        ("ApplyingFileChanges", "zh-Hant") => "正在套用檔案變更",
        ("ApplyingFileChanges", "ja") => "ファイル変更を適用中",
        ("ApplyingFileChanges", "ko") => "파일 변경 사항 적용 중",
        ("ApplyingFileChanges", "de") => "Dateiänderungen werden angewendet",
        ("ApplyingFileChanges", "es") => "Aplicando cambios de archivos",
        ("ApplyingFileChanges", "fr") => "Application des modifications de fichiers",
        ("ApplyingFileChanges", "ru") => "Применение изменений файлов",
        ("ApplyingFileChanges", _) => "Applying file changes",
        _ => "Calling",
    }
}

fn format_tool_progress_delta(verb: &str, detail: &str) -> String {
    let localized_verb = localized_tool_verb(verb);
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        return format!("\n> {localized_verb}…\n");
    }
    let single_line: String = trimmed
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(120)
        .collect();
    let suffix = if trimmed.chars().count() > 120 { "…" } else { "" };
    format!("\n> {localized_verb} `{single_line}{suffix}`…\n")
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

fn emit_codex_item_started_progress(item: &Value, events: &mut Vec<ExternalAgentStreamEvent>) {
    match item["type"].as_str().unwrap_or("") {
        "command_execution" | "commandExecution" => {
            let cmd = item["command"]
                .as_str()
                .or_else(|| item.pointer("/command/0").and_then(Value::as_str))
                .unwrap_or("");
            events.push(ExternalAgentStreamEvent::ReasoningDelta(
                format_tool_progress_delta("Running", cmd),
            ));
        }
        "mcp_tool_call" | "mcpToolCall" | "tool_call" | "toolCall" => {
            let name = item["tool"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .unwrap_or("tool");
            events.push(ExternalAgentStreamEvent::ReasoningDelta(
                format_tool_progress_delta("Calling", name),
            ));
        }
        "file_change" | "fileChange" => {
            events.push(ExternalAgentStreamEvent::ReasoningDelta(
                format_tool_progress_delta("ApplyingFileChanges", ""),
            ));
        }
        _ => {}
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
                    if let Some(tool_name) = su
                        .pointer("/tool_call/name")
                        .and_then(Value::as_str)
                        .or_else(|| su["tool_name"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        events.push(ExternalAgentStreamEvent::ReasoningDelta(
                            format_tool_progress_delta("Calling", tool_name),
                        ));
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
                                    events.push(ExternalAgentStreamEvent::ReasoningDelta(
                                        format_tool_progress_delta("Calling", name),
                                    ));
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
                                _ => {}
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
                                _ => {}
                            }
                        }
                    }
                    state.claude_streamed_text_in_msg = false;
                    state.claude_streamed_thinking_in_msg = false;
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
                    emit_codex_item_started_progress(&v["item"], &mut events);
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
                    if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                        match item["type"].as_str().unwrap_or("") {
                            "agent_message" | "agentMessage" => {
                                emit_codex_completed_item(state, item_id, t, false, &mut events);
                            }
                            "reasoning" => {
                                emit_codex_completed_item(state, item_id, t, true, &mut events);
                            }
                            _ => {}
                        }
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
            } else if matches!(ev_type, "tool_use" | "tool_call")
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
                let should_report = match part_id {
                    Some(ref pid) => state.opencode_reported_tool_part_ids.insert(pid.clone()),
                    None => true,
                };
                if should_report {
                    events.push(ExternalAgentStreamEvent::ReasoningDelta(
                        format_tool_progress_delta("Calling", tool_name),
                    ));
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
                    let name = v["name"]
                        .as_str()
                        .or_else(|| v["tool"].as_str())
                        .or_else(|| v.pointer("/tool_call/name").and_then(Value::as_str))
                        .unwrap_or("tool");
                    events.push(ExternalAgentStreamEvent::ReasoningDelta(
                        format_tool_progress_delta("Calling", name),
                    ));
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

pub(crate) fn build_external_agent_args(
    agent: ExternalAgentId,
    prompt: &str,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
) -> Vec<String> {
    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_effort = sanitize_reasoning_effort(reasoning_effort);
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    let mut args: Vec<String> = Vec::new();
    match agent {
        ExternalAgentId::Codex => {
            args.push("exec".into());
            if clean_session.is_some() {
                args.push("resume".into());
            }
            args.extend(["--json", "--skip-git-repo-check"].map(String::from));
            push_flag_opt(&mut args, "--model", clean_model);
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
            args.extend(
                ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
                    .map(String::from),
            );
            push_flag_opt(&mut args, "--model", clean_model);
            push_flag_opt(&mut args, "--effort", clean_effort);
            push_flag_opt(&mut args, "--resume", clean_session);
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
        ExternalAgentId::Antigravity => {
            args.extend(["--output-format", "stream-json"].map(String::from));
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
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
        ExternalAgentId::Dsh => {
            args.extend(
                ["--profile", "headless", "--json", "--approval-policy", "never"].map(String::from),
            );
            push_flag_opt(&mut args, "--session-id", clean_session);
            if prompt.starts_with('-') {
                args.push("--".into());
            }
            args.push(prompt.into());
        }
    }
    args
}

struct ChildThreadsGuard {
    finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
    stdout_handle: Option<std::thread::JoinHandle<()>>,
    stderr_handle: Option<std::thread::JoinHandle<String>>,
}

impl Drop for ChildThreadsGuard {
    fn drop(&mut self) {
        self.finished
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(h) = self.watcher.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stdout_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_handle.take() {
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

fn spawn_stderr_reader(
    stderr: Option<std::process::ChildStderr>,
) -> Option<std::thread::JoinHandle<String>> {
    stderr.map(|err| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let mut r = std::io::BufReader::new(err);
            let _ = std::io::Read::read_to_string(&mut r, &mut s);
            s
        })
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
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_event: &mut F,
) -> CodexAppServerAttempt
where
    F: FnMut(ExternalAgentStreamEvent),
{
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_effort = sanitize_reasoning_effort(reasoning_effort);
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = build_windows_safe_command(bin_path);
    apply_provider_execution_env("codex", &mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut app_server_args = vec!["app-server".to_string()];
    if enable_mcp_bridge {
        if let Some((nola_exe_str, mcp_args)) = resolve_nola_mcp_bridge_command(workspace, db_path) {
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
    let stderr_handle = spawn_stderr_reader(child.stderr.take());

    let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
    let stdout_handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = String::new();
        loop {
            buf.clear();
            match reader.read_line(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if line_tx.send(std::mem::take(&mut buf)).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut cleanup = ChildThreadsGuard {
        finished: Arc::clone(&finished),
        watcher: Some(watcher),
        stdout_handle: Some(stdout_handle),
        stderr_handle,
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
    let mut thread_params = json!({
        "cwd": workspace_str,
        "approvalPolicy": "never",
        "sandbox": "workspace-write",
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
        "approvalPolicy": "never",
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
        return CodexAppServerAttempt::FallbackToExec;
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
                if !turn_started && acc_text.is_empty() {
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

        // Safely reply to any unexpected server-initiated JSON-RPC request so it never deadlocks.
        if let (Some(req_id), Some(_req_method)) =
            (v.get("id"), v.get("method").and_then(Value::as_str))
        {
            let _ = send_rpc(
                &mut stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "decision": "decline" }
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
                emit_codex_item_started_progress(&params["item"], &mut events);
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
                    _ => {}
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
                if status.eq_ignore_ascii_case("failed") {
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
    if let Some(h) = cleanup.stdout_handle.take() {
        let _ = h.join();
    }
    let stderr_text = cleanup
        .stderr_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let was_cancelled = cancel.load(Ordering::Acquire);
    if !was_cancelled && !turn_started && !turn_completed && acc_text.is_empty() {
        return CodexAppServerAttempt::FallbackToExec;
    }
    if !was_cancelled {
        if let Some(err) = stream_error {
            return CodexAppServerAttempt::Completed(Err(err));
        }
        if !turn_completed && acc_text.trim().is_empty() {
            let detail = stderr_text.trim();
            return CodexAppServerAttempt::Completed(Err(if detail.is_empty() {
                "codex app-server exited before completing turn".to_string()
            } else {
                format!(
                    "codex failed: {}",
                    detail.chars().take(400).collect::<String>()
                )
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

pub(crate) fn run_external_agent_turn<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    db_path: Option<&std::path::Path>,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut on_event: F,
) -> Result<ExternalAgentRunResult, String>
where
    F: FnMut(ExternalAgentStreamEvent),
{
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
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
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
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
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
                external_model,
                None,
                external_session_id,
                enable_mcp_bridge,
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
fn attach_nola_mcp_bridge(
    agent: ExternalAgentId,
    workspace: &Path,
    db_path: Option<&Path>,
    cmd: &mut std::process::Command,
    args: &mut Vec<String>,
) -> Option<TempMcpConfigGuard> {
    let (nola_exe_str, mcp_args) = resolve_nola_mcp_bridge_command(workspace, db_path)?;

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
                // Insert `--mcp-config <path>` before the trailing prompt (and optional `--`).
                let insert_at = args
                    .iter()
                    .position(|a| a == "--")
                    .unwrap_or_else(|| args.len().saturating_sub(1));
                args.insert(insert_at, temp_path.to_string_lossy().to_string());
                args.insert(insert_at, "--mcp-config".to_string());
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
            // which ignores per-invocation OPENCODE_CONFIG_CONTENT. Pass --standalone
            // so the local Nola MCP bridge is active for this turn.
            if !args.iter().any(|a| a == "--standalone") {
                let insert_at = if args.first().map(String::as_str) == Some("run") { 1 } else { 0 };
                args.insert(insert_at, "--standalone".to_string());
            }
            None
        }
        ExternalAgentId::Antigravity | ExternalAgentId::Dsh => None,
    }
}

fn run_external_agent_turn_once<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    db_path: Option<&std::path::Path>,
    external_model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    enable_mcp_bridge: bool,
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_event: &mut F,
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

    if agent == ExternalAgentId::Codex {
        if let CodexAppServerAttempt::Completed(result) = run_codex_app_server_turn(
            &bin_path,
            prompt,
            workspace,
            db_path,
            external_model,
            reasoning_effort,
            external_session_id,
            enable_mcp_bridge,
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
    );
    let _mcp_bridge_guard = if enable_mcp_bridge {
        attach_nola_mcp_bridge(agent, workspace, db_path, &mut cmd, &mut args)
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
    let stderr = child.stderr.take();

    let finished = Arc::new(AtomicBool::new(false));
    let reaped = Arc::new(Mutex::new(false));
    let watcher = spawn_cancel_watcher(child_pid, cancel, &finished, &reaped);
    let stderr_handle = spawn_stderr_reader(stderr);
    let mut threads_guard = ChildThreadsGuard {
        finished: Arc::clone(&finished),
        watcher: Some(watcher),
        stdout_handle: None,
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
    let mut stream_state = ExternalStreamState::default();

    let mut reader = BufReader::new(stdout);
    let mut line_buf: Vec<u8> = Vec::with_capacity(4096);
    loop {
        if cancel.load(Ordering::Acquire) {
            signal_child_process_group_if_unreaped(child_pid, &reaped, Some(&finished));
            break;
        }
        line_buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut line_buf) else { break };
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&line_buf);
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
                | ExternalAgentStreamEvent::ReasoningDelta(_) => {}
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
        nola_engine::expert_executor::register_scoped_external_runner(Arc::new(
            |owner, req: nola_engine::expert_executor::ExternalExpertTurnRequest,
             on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta)| {
                let mut acc_reasoning = String::new();
                let enable_mcp_bridge = match owner {
                    Some((store, id)) => conversation_mcp_bridge_enabled(store, id),
                    // Never inherit another conversation or database's last toggle.
                    None => false,
                };
                let res = run_external_agent_turn(
                    &req.backend,
                    &req.prompt,
                    &req.workspace,
                    None,
                    req.model.as_deref(),
                    req.reasoning_effort.as_deref(),
                    None,
                    enable_mcp_bridge,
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
