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

fn run_command_with_timeout(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(bin);
    apply_real_user_env(&mut cmd);
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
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
                    let _ = child.kill();
                    let _ = child.wait();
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

    let cache = codex_home()
        .and_then(|p| std::fs::File::open(p.join("models_cache.json")).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok());
    let models: Vec<Value> = cache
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
        .collect();
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
        default_reasoning_effort,
    }
}

fn claude_catalog_info() -> ExternalCatalogInfo {
    let settings = home_dir()
        .and_then(|h| std::fs::read_to_string(h.join(".claude/settings.json")).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let default_model_id = settings
        .as_ref()
        .and_then(|v| v["model"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let default_reasoning_effort = settings
        .as_ref()
        .and_then(|v| v["effortLevel"].as_str().or_else(|| v["effort"].as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let efforts = ["low", "medium", "high", "xhigh", "max"];
    let mut models = vec![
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
    if let Some(ref custom) = default_model_id {
        if !["opus", "sonnet", "haiku"].contains(&custom.as_str()) {
            models.insert(
                0,
                json!({
                    "id": custom,
                    "display_name": custom,
                    "is_default": true,
                    "supports_reasoning": true,
                    "reasoning_efforts": efforts,
                    "default_reasoning_effort": default_reasoning_effort.as_deref().unwrap_or("medium")
                }),
            );
        }
    }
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

fn opencode_catalog_info() -> ExternalCatalogInfo {
    let cfg = home_dir()
        .and_then(|h| std::fs::read_to_string(h.join(".config/opencode/opencode.json")).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let default_model_id = cfg
        .as_ref()
        .and_then(|v| v["model"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let efforts = ["minimal", "low", "medium", "high", "max"];
    let mut models = Vec::new();
    if let Some(providers) = cfg.as_ref().and_then(|c| c.get("provider")).and_then(Value::as_object) {
        for (prov_id, prov_val) in providers {
            if let Some(prov_models) = prov_val.get("models").and_then(Value::as_object) {
                for (model_id, model_val) in prov_models {
                    let full_id = format!("{prov_id}/{model_id}");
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
    ExternalCatalogInfo {
        models: json!(models),
        default_model_id,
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
        ExternalAgentId::OpenCode => opencode_catalog_info(),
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

fn http_get_json(url: &str, headers: &[(&str, &str)]) -> Result<Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| format!("http client init failed: {e}"))?;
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
    };
    if let Ok(mut guard) = usage_cache().lock() {
        guard.insert(id.to_string(), (Instant::now(), fresh.clone()));
    }
    fresh
}

pub(crate) fn query_usage(backend_id: Option<&str>, force_refresh: bool) -> Vec<Value> {
    let filter_agent = backend_id.and_then(ExternalAgentId::parse);
    if backend_id.is_some() && filter_agent.is_none() {
        return Vec::new();
    }
    let targets: Vec<&ExternalAgentSpec> = SUPPORTED_EXTERNAL_AGENTS
        .iter()
        .filter(|spec| filter_agent.is_none_or(|target| spec.id == target))
        .collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|spec| {
                s.spawn(move || {
                    let bin = resolve_agent_binary(spec);
                    let available = bin.is_some();
                    let version = bin.as_deref().and_then(probe_binary_version);
                    let catalog = catalog_info_for(spec.id, bin.as_deref());
                    let usage = cached_usage(spec.id, bin.as_deref(), version.as_deref(), force_refresh);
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
    })
}

pub(crate) fn inventory(experts_only: bool) -> Vec<Value> {
    inventory_with_usage(experts_only, false)
}

pub(crate) fn inventory_with_usage(_experts_only: bool, include_usage: bool) -> Vec<Value> {
    let ver = env!("CARGO_PKG_VERSION");
    let mut backends = vec![json!({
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
    })];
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
                    let mut entry = json!({
                        "id": spec.canonical_id,
                        "display_name": spec.display_name,
                        "availability": if available { "available" } else { "unavailable" },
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
                    });
                    if include_usage {
                        entry["usage_quota"] =
                            cached_usage(spec.id, bin.as_deref(), version.as_deref(), false);
                    }
                    entry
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
                    if let Some(u_val) = v.pointer("/message/usage").or_else(|| v.get("usage")) {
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
            if let Some(t) = v
                .pointer("/part/text")
                .and_then(Value::as_str)
                .or_else(|| v["text"].as_str())
                .or_else(|| v["delta"].as_str())
                .filter(|s| !s.is_empty())
            {
                events.push(ExternalAgentStreamEvent::TextDelta(t.to_string()));
            }
            let ev_type = v["type"].as_str().unwrap_or("");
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
                && !s.eq_ignore_ascii_case("default")
                && !s.eq_ignore_ascii_case("auto")
                && !s.eq_ignore_ascii_case("none")
        });
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    let mut args: Vec<String> = Vec::new();
    match agent {
        ExternalAgentId::Codex => {
            if let Some(sid) = clean_session {
                args.extend(["exec", "resume", "--json", "--skip-git-repo-check"].map(String::from));
                if let Some(m) = clean_model {
                    args.push("--model".into());
                    args.push(m.into());
                }
                if let Some(eff) = clean_effort {
                    args.push("-c".into());
                    args.push(format!("model_reasoning_effort=\"{eff}\""));
                }
                args.push(sid.into());
                args.push(prompt.into());
            } else {
                args.extend(["exec", "--json", "--skip-git-repo-check"].map(String::from));
                if let Some(m) = clean_model {
                    args.push("--model".into());
                    args.push(m.into());
                }
                if let Some(eff) = clean_effort {
                    args.push("-c".into());
                    args.push(format!("model_reasoning_effort=\"{eff}\""));
                }
                args.push(prompt.into());
            }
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
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let agent = ExternalAgentId::parse(backend)
        .ok_or_else(|| format!("Unsupported external agent backend: {}", backend.trim()))?;
    let spec = agent.spec();
    let normalized = spec.canonical_id;
    let bin_path = resolve_agent_binary(spec)
        .ok_or_else(|| format!("External agent binary for '{normalized}' not found on PATH"))?;

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let mut cmd = Command::new(&bin_path);
    apply_real_user_env(&mut cmd);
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
    let cancel_watcher = Arc::clone(cancel);
    let finished_watcher = Arc::clone(&finished);
    let watcher = std::thread::spawn(move || {
        while !finished_watcher.load(Ordering::Acquire) {
            if cancel_watcher.load(Ordering::Acquire) {
                #[cfg(unix)]
                unsafe {
                    libc::kill(child_pid as libc::pid_t, libc::SIGTERM);
                }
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
            let _ = child.kill();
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

    let status = child.wait().map_err(|e| format!("Failed waiting for {normalized}: {e}"))?;
    finished.store(true, Ordering::Release);
    let _ = watcher.join();
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let was_cancelled = cancel.load(Ordering::Acquire);
    let final_text = if !acc_text.trim().is_empty() {
        acc_text
    } else if let Some(fb) = fallback_text {
        fb
    } else {
        acc_text
    };

    if !was_cancelled {
        if let Some(err) = stream_error {
            if final_text.trim().is_empty() {
                return Err(err);
            }
        }
        if !status.success() && final_text.trim().is_empty() {
            let detail = stderr_text.trim();
            return Err(if detail.is_empty() {
                format!("{normalized} exited with status {status}")
            } else {
                format!("{normalized} failed: {}", detail.chars().take(400).collect::<String>())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_external_stream_line_handles_antigravity_claude_and_codex() {
        let agy_init = r#"{"event":"init","conversation_id":"conv-agy-1","init":{}}"#;
        assert_eq!(
            parse_external_stream_line("antigravity", agy_init),
            vec![ExternalAgentStreamEvent::SessionStarted("conv-agy-1".into())]
        );
        let agy_delta = r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"Hello"}}"#;
        assert_eq!(
            parse_external_stream_line("antigravity", agy_delta),
            vec![ExternalAgentStreamEvent::TextDelta("Hello".into())]
        );

        let claude_asst = r#"{"type":"assistant","session_id":"sid-1","message":{"model":"claude-sonnet-5-5","content":[{"type":"text","text":"Hi"}]}}"#;
        let claude_evs = parse_external_stream_line("claude_code", claude_asst);
        assert!(claude_evs.contains(&ExternalAgentStreamEvent::SessionStarted("sid-1".into())));
        assert!(claude_evs.contains(&ExternalAgentStreamEvent::ModelReported("claude-sonnet-5-5".into())));
        assert!(claude_evs.contains(&ExternalAgentStreamEvent::TextDelta("Hi".into())));

        let codex_msg = r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done"}}"#;
        assert_eq!(
            parse_external_stream_line("codex", codex_msg),
            vec![ExternalAgentStreamEvent::TextDelta("Done".into())]
        );
    }

    #[test]
    fn parse_external_stream_line_extracts_usage_from_all_four_clis() {
        // 1. Codex turn.completed
        let codex_done = r#"{"type":"turn.completed","usage":{"input_tokens":1200,"cached_input_tokens":900,"output_tokens":150,"reasoning_output_tokens":40}}"#;
        let codex_evs = parse_external_stream_line("codex", codex_done);
        assert_eq!(
            codex_evs,
            vec![ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
                input_tokens: 1200,
                output_tokens: 150,
                cache_read_tokens: 900,
                cache_write_tokens: 0,
                reasoning_tokens: 40,
                usage_reported: true,
            })]
        );

        // 2. Claude Code assistant + result
        let claude_asst = r#"{"type":"assistant","session_id":"c-1","message":{"model":"claude-sonnet","usage":{"input_tokens":500,"output_tokens":80,"cache_read_input_tokens":400,"cache_creation_input_tokens":50},"content":[{"type":"text","text":"ok"}]}}"#;
        let claude_evs = parse_external_stream_line("claude_code", claude_asst);
        assert!(claude_evs.contains(&ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
            input_tokens: 500,
            output_tokens: 80,
            cache_read_tokens: 400,
            cache_write_tokens: 50,
            reasoning_tokens: 0,
            usage_reported: true,
        })));
        let claude_res = r#"{"type":"result","result":"done","usage":{"input_tokens":600,"output_tokens":100,"cache_read_input_tokens":450,"cache_creation_input_tokens":20}}"#;
        let claude_res_evs = parse_external_stream_line("claude_code", claude_res);
        assert!(claude_res_evs.contains(&ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
            input_tokens: 600,
            output_tokens: 100,
            cache_read_tokens: 450,
            cache_write_tokens: 20,
            reasoning_tokens: 0,
            usage_reported: true,
        })));

        // 3. Antigravity result + step_update
        let agy_res = r#"{"event":"result","result":{"conversation_id":"agy-9","status":"SUCCESS","response":"hi","usage":{"inputTokens":2000,"outputTokens":300,"cachedReadTokens":1500,"cachedWriteTokens":100,"thoughtTokens":75}}}"#;
        let agy_evs = parse_external_stream_line("antigravity", agy_res);
        assert!(agy_evs.contains(&ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
            input_tokens: 2000,
            output_tokens: 300,
            cache_read_tokens: 1500,
            cache_write_tokens: 100,
            reasoning_tokens: 75,
            usage_reported: true,
        })));

        // 4. OpenCode step_finish
        let oc_finish = r#"{"type":"step_finish","sessionID":"oc-7","part":{"tokens":{"input":800,"output":120,"reasoning":30,"cache":{"read":600,"write":40}}}}"#;
        let oc_evs = parse_external_stream_line("opencode", oc_finish);
        assert!(oc_evs.contains(&ExternalAgentStreamEvent::SessionStarted("oc-7".into())));
        assert!(oc_evs.contains(&ExternalAgentStreamEvent::Usage(nola_types::TokenUsage {
            input_tokens: 800,
            output_tokens: 120,
            cache_read_tokens: 600,
            cache_write_tokens: 40,
            reasoning_tokens: 30,
            usage_reported: true,
        })));
    }

    #[test]
    fn external_session_id_and_usage_persist_to_store() {
        let store = nola_store::Store::open_in_memory().unwrap();
        assert_eq!(load_persisted_external_session_id(&store, "conv-1", "codex"), None);
        persist_external_session_id(&store, "conv-1", "codex", "thread-abc");
        assert_eq!(
            load_persisted_external_session_id(&store, "conv-1", "codex").as_deref(),
            Some("thread-abc")
        );

        persist_external_turn_usage(
            &store,
            "conv-1",
            &nola_types::TokenUsage {
                input_tokens: 1000,
                output_tokens: 200,
                cache_read_tokens: 750,
                cache_write_tokens: 50,
                reasoning_tokens: 25,
                usage_reported: true,
            },
        );
        let loaded = nola_engine::load_session_usage(&store, "conv-1");
        assert_eq!(loaded.input_tokens, 1000);
        assert_eq!(loaded.output_tokens, 200);
        assert_eq!(loaded.cache_read_tokens, 750);
        assert_eq!(loaded.cache_write_tokens, 50);
        assert_eq!(loaded.reasoning_tokens, 25);
        assert!(loaded.usage_reported);
    }

    #[test]
    fn parse_codex_wham_usage_extracts_remaining_percent_and_credits() {
        let sample = json!({
            "plan_type": "prolite",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": {
                    "used_percent": 18,
                    "limit_window_seconds": 604800,
                    "reset_after_seconds": 585299,
                    "reset_at": 1797231334
                }
            },
            "credits": {
                "has_credits": true,
                "unlimited": false,
                "balance": "12.50"
            }
        });
        let parsed = parse_codex_wham_usage(&sample);
        assert_eq!(parsed["available"], true);
        assert_eq!(parsed["plan_type"], "prolite");
        assert_eq!(parsed["used_percent"], 18);
        assert_eq!(parsed["remaining_percent"], 82);
        assert_eq!(parsed["credits_balance"], "12.50");
        assert_eq!(parsed["summary"], "Prolite · 82% left (7d) · Credits: 12.50");
    }

    #[test]
    fn parse_claude_oauth_usage_extracts_five_hour_window() {
        let sample = json!({
            "five_hour": { "utilization": 25.0 },
            "seven_day": { "utilization": 10.0 }
        });
        let parsed = parse_claude_oauth_usage(&sample);
        assert_eq!(parsed["available"], true);
        assert_eq!(parsed["remaining_percent"], 75);
        assert_eq!(parsed["summary"], "75% left (5h)");
    }

    #[test]
    fn catalog_inventory_and_usage_converge_to_core_supported_external_agents() {
        let expected_ids: Vec<&str> = SUPPORTED_EXTERNAL_AGENTS
            .iter()
            .map(|spec| spec.canonical_id)
            .collect();
        let expected_names: Vec<&str> = SUPPORTED_EXTERNAL_AGENTS
            .iter()
            .map(|spec| spec.display_name)
            .collect();

        let catalog = execution_backend_catalog();
        assert_eq!(catalog[0]["id"], "nola");
        let catalog_ext_ids: Vec<&str> = catalog[1..]
            .iter()
            .filter_map(|v| v["id"].as_str())
            .collect();
        let catalog_ext_names: Vec<&str> = catalog[1..]
            .iter()
            .filter_map(|v| v["display_name"].as_str())
            .collect();
        assert_eq!(catalog_ext_ids, expected_ids);
        assert_eq!(catalog_ext_names, expected_names);

        let inv = inventory(false);
        assert_eq!(inv[0]["id"], "nola");
        let inv_ext_ids: Vec<&str> = inv[1..]
            .iter()
            .filter_map(|v| v["id"].as_str())
            .collect();
        let inv_ext_names: Vec<&str> = inv[1..]
            .iter()
            .filter_map(|v| v["display_name"].as_str())
            .collect();
        assert_eq!(inv_ext_ids, expected_ids);
        assert_eq!(inv_ext_names, expected_names);

        // Aliases are accepted by is_external_backend.
        for spec in SUPPORTED_EXTERNAL_AGENTS {
            assert!(is_external_backend(Some(spec.canonical_id)));
            for alias in spec.aliases {
                assert!(is_external_backend(Some(alias)));
            }
        }
        assert!(!is_external_backend(Some("nola")));
        assert!(!is_external_backend(Some("nonexistent_agent")));
    }

    #[test]
    fn parse_agy_usage_json_extracts_tightest_remaining_and_buckets() {
        let sample = json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 0.6048,
                                    "reset_time": "2026-12-12T21:51:29Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "window": "5h",
                                    "remaining_fraction": 0.8102,
                                    "reset_time": "2026-12-08T07:34:50Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        });
        let parsed = parse_agy_usage_json(&sample);
        assert_eq!(parsed["available"], true);
        assert_eq!(parsed["source"], "agy_usage_cli");
        assert_eq!(parsed["remaining_percent"], 60);
        assert_eq!(parsed["used_percent"], 40);
        assert_eq!(parsed["reset_at"], "2026-12-12T21:51:29Z");
        assert!(parsed["summary"].as_str().unwrap().contains("60% (weekly)"));
        assert!(parsed["summary"].as_str().unwrap().contains("81% (5h)"));
    }

    #[test]
    fn build_external_agent_args_injects_verified_model_and_effort_flags() {
        let codex = build_external_agent_args(
            ExternalAgentId::Codex,
            "hi",
            Some("gpt-6.2-sol"),
            Some("high"),
            None,
        );
        assert!(codex.windows(2).any(|w| w == ["--model", "gpt-6.2-sol"]));
        assert!(codex
            .windows(2)
            .any(|w| w == ["-c", "model_reasoning_effort=\"high\""]));

        let claude = build_external_agent_args(
            ExternalAgentId::ClaudeCode,
            "hi",
            Some("opus"),
            Some("xhigh"),
            Some("sess-1"),
        );
        assert!(claude.windows(2).any(|w| w == ["--model", "opus"]));
        assert!(claude.windows(2).any(|w| w == ["--effort", "xhigh"]));
        assert!(claude.windows(2).any(|w| w == ["--resume", "sess-1"]));

        let agy = build_external_agent_args(
            ExternalAgentId::Antigravity,
            "hi",
            Some("gemini-4-neon"),
            Some("max"),
            None,
        );
        assert!(agy.windows(2).any(|w| w == ["--model", "gemini-4-neon"]));
        assert!(agy.windows(2).any(|w| w == ["--effort", "max"]));

        let opencode = build_external_agent_args(
            ExternalAgentId::OpenCode,
            "hi",
            Some("anthropic/claude-opus"),
            Some("high"),
            None,
        );
        assert!(opencode
            .windows(2)
            .any(|w| w == ["--model", "anthropic/claude-opus"]));
        assert!(opencode.windows(2).any(|w| w == ["--variant", "high"]));
        assert!(opencode.iter().any(|a| a == "--thinking"));

        // "default" / "auto" effort leaves agent's own default untouched.
        let default_eff = build_external_agent_args(
            ExternalAgentId::ClaudeCode,
            "hi",
            None,
            Some("default"),
            None,
        );
        assert!(!default_eff.iter().any(|a| a == "--effort"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn real_external_agent_discovery_works_under_macos_isolated_runtime_home_and_minimal_path() {
        static ENV_LOCK: Mutex<()> = Mutex::new(());
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let orig_home = std::env::var_os("HOME");
        let orig_real_home = std::env::var_os("NOLA_REAL_HOME");
        let orig_xdg_cfg = std::env::var_os("XDG_CONFIG_HOME");
        let orig_path = std::env::var_os("PATH");

        let real_home = orig_home
            .as_ref()
            .map(PathBuf::from)
            .expect("HOME must be set on macOS");
        let isolated_home = real_home.join("Library/Application Support/Nola/Runtime/Home");
        let isolated_xdg = real_home.join("Library/Application Support/Nola/Configuration");

        struct EnvRestore {
            orig_home: Option<std::ffi::OsString>,
            orig_real_home: Option<std::ffi::OsString>,
            orig_xdg_cfg: Option<std::ffi::OsString>,
            orig_path: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match &self.orig_home {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
                match &self.orig_real_home {
                    Some(v) => std::env::set_var("NOLA_REAL_HOME", v),
                    None => std::env::remove_var("NOLA_REAL_HOME"),
                }
                match &self.orig_xdg_cfg {
                    Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                    None => std::env::remove_var("XDG_CONFIG_HOME"),
                }
                match &self.orig_path {
                    Some(v) => std::env::set_var("PATH", v),
                    None => std::env::remove_var("PATH"),
                }
            }
        }
        let _restore = EnvRestore {
            orig_home,
            orig_real_home,
            orig_xdg_cfg,
            orig_path,
        };

        // Simulate exact macOS Nola GUI runtime environment (isolated HOME + XDG + minimal PATH).
        std::env::remove_var("NOLA_REAL_HOME");
        std::env::set_var("HOME", &isolated_home);
        std::env::set_var("XDG_CONFIG_HOME", &isolated_xdg);
        std::env::set_var("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");

        assert_eq!(
            home_dir().as_deref(),
            Some(real_home.as_path()),
            "home_dir() must recover real user home when HOME points to Nola Runtime/Home"
        );

        // If real ~/.codex/models_cache.json exists on this host, real Codex models MUST be discovered.
        if real_home.join(".codex/models_cache.json").is_file() {
            let codex_catalog = codex_catalog_info();
            let models = codex_catalog.models.as_array().cloned().unwrap_or_default();
            assert!(
                !models.is_empty(),
                "Codex must discover real models from ~/.codex/models_cache.json even under isolated Runtime/Home"
            );
        }

        // If real agy binary exists on this host, binary discovery MUST succeed under minimal PATH + isolated HOME,
        // and running `agy usage --json` via run_command_with_timeout must reuse real user auth without OAuth paste prompt.
        if let Some(agy_bin) = resolve_agent_binary(ExternalAgentId::Antigravity.spec()) {
            let ver = run_command_with_timeout(&agy_bin, &["--version"], Duration::from_secs(5));
            assert!(
                ver.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "real agy --version must succeed under isolated HOME & minimal PATH"
            );
            if real_home.join(".gemini/antigravity-cli").is_dir() {
                let usage_raw = run_command_with_timeout(
                    &agy_bin,
                    &["usage", "--json"],
                    Duration::from_secs(15),
                );
                let usage_text = usage_raw.unwrap_or_default();
                assert!(
                    usage_text.contains("\"SUCCESS\""),
                    "real agy usage --json must reuse real auth under isolated Runtime/Home (got: {usage_text})"
                );
            }
        }
    }
}
