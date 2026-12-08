// SPDX-License-Identifier: Apache-2.0
//! Host execution backend discovery and usage/quota probing for CLI, Web, and native clients.
use nola_modules::local_models_plugins::find_binary_on_path;
use nola_types::{
    is_supported_external_agent, ExternalAgentId, ExternalAgentSpec, SUPPORTED_EXTERNAL_AGENTS,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE_CACHE_TTL: Duration = Duration::from_secs(60);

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
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".codex")))
}

fn codex_catalog() -> Value {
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
            Some(json!({
                "id": v["slug"].as_str()?,
                "display_name": v["display_name"].as_str().or(v["slug"].as_str())?,
                "is_default": false,
                "supports_reasoning": v["supported_reasoning_levels"].as_array().is_some_and(|a| !a.is_empty()),
                "context_window": v["context_window"].as_u64()
            }))
        })
        .collect();
    json!(models)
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

fn query_antigravity_usage(available: bool) -> Value {
    if !available {
        return json!({
            "available": false,
            "source": "antigravity_local",
            "queried_at_ms": now_ms()
        });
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

fn cached_usage(agent: ExternalAgentId, available: bool, force_refresh: bool) -> Value {
    let id = agent.as_str();
    if !force_refresh {
        if let Ok(guard) = usage_cache().lock() {
            if let Some((ts, val)) = guard.get(id) {
                if ts.elapsed() < USAGE_CACHE_TTL {
                    return val.clone();
                }
            }
        }
    }
    let fresh = match agent {
        ExternalAgentId::Codex => query_codex_usage(),
        ExternalAgentId::ClaudeCode => query_claude_usage(),
        ExternalAgentId::Antigravity => query_antigravity_usage(available),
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
    let mut out = Vec::new();
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        if let Some(target) = filter_agent {
            if spec.id != target {
                continue;
            }
        }
        let available = resolve_agent_binary(spec).is_some();
        let usage = cached_usage(spec.id, available, force_refresh);
        out.push(json!({
            "id": spec.canonical_id,
            "display_name": spec.display_name,
            "available": available,
            "usage_quota": usage
        }));
    }
    out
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
    for spec in SUPPORTED_EXTERNAL_AGENTS {
        let available = resolve_agent_binary(spec).is_some();
        let diagnostic = if available {
            Value::Null
        } else {
            json!(format!("{} binary not found on PATH", spec.binary_name))
        };
        let models = if available && spec.id == ExternalAgentId::Codex {
            codex_catalog()
        } else {
            json!([])
        };
        let mut entry = json!({
            "id": spec.canonical_id,
            "display_name": spec.display_name,
            "availability": if available { "available" } else { "unavailable" },
            "available": available,
            "version": Value::Null,
            "diagnostic": diagnostic,
            "models": models,
            "default_model_id": Value::Null,
            "capabilities": {
                "supports_permission_bridge": spec.supports_permission_bridge,
                "supports_cancel": spec.supports_cancel,
                "supports_resume": spec.supports_resume
            }
        });
        if include_usage {
            entry["usage_quota"] = cached_usage(spec.id, available, false);
        }
        backends.push(entry);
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
    FinalFallback(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub(crate) struct ExternalAgentRunResult {
    pub(crate) final_text: String,
    pub(crate) reported_model: Option<String>,
    pub(crate) cancelled: bool,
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
                }
                "result" => {
                    let r = &v["result"];
                    if let Some(cid) = r["conversation_id"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::SessionStarted(cid.to_string()));
                    }
                    if let Some(resp) = r["response"].as_str().filter(|s| !s.is_empty()) {
                        events.push(ExternalAgentStreamEvent::FinalFallback(resp.to_string()));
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
                }
                "result" => {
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
        }
    }
    events
}

pub(crate) fn run_external_agent_turn<F>(
    backend: &str,
    prompt: &str,
    workspace: &std::path::Path,
    external_model: Option<&str>,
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

    let mut cmd = Command::new(&bin_path);
    cmd.current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let clean_model = external_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_session = external_session_id.map(str::trim).filter(|s| !s.is_empty());

    match agent {
        ExternalAgentId::Codex => {
            if let Some(sid) = clean_session {
                cmd.args(["exec", "resume", "--json", "--skip-git-repo-check", sid, prompt]);
            } else {
                cmd.args(["exec", "--json", "--skip-git-repo-check"]);
                if let Some(m) = clean_model {
                    cmd.args(["--model", m]);
                }
                cmd.arg(prompt);
            }
        }
        ExternalAgentId::ClaudeCode => {
            cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
            if let Some(m) = clean_model {
                cmd.args(["--model", m]);
            }
            if let Some(sid) = clean_session {
                cmd.args(["--resume", sid]);
            }
            cmd.arg(prompt);
        }
        ExternalAgentId::Antigravity => {
            cmd.args(["--output-format", "stream-json"]);
            if let Some(m) = clean_model {
                cmd.args(["--model", m]);
            }
            if let Some(sid) = clean_session {
                cmd.args(["--resume", sid]);
            }
            cmd.args(["-p", prompt]);
        }
        ExternalAgentId::OpenCode => {
            cmd.args(["run", "--format", "json"]);
            if let Some(m) = clean_model {
                cmd.args(["--model", m]);
            }
            if let Some(sid) = clean_session {
                cmd.args(["--session", sid]);
            }
            cmd.arg(prompt);
        }
    }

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
                ExternalAgentStreamEvent::FinalFallback(f) => {
                    fallback_text = Some(f.clone());
                }
                ExternalAgentStreamEvent::Error(e) => {
                    stream_error = Some(e.clone());
                }
                ExternalAgentStreamEvent::ReasoningDelta(_)
                | ExternalAgentStreamEvent::SessionStarted(_) => {}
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
}
