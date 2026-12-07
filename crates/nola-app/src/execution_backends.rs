// SPDX-License-Identifier: Apache-2.0
//! Host execution backend discovery and usage/quota probing for CLI, Web, and native clients.
use nola_modules::local_models_plugins::find_binary_on_path;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE_CACHE_TTL: Duration = Duration::from_secs(60);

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

fn cached_usage(id: &str, available: bool, force_refresh: bool) -> Value {
    if !force_refresh {
        if let Ok(guard) = usage_cache().lock() {
            if let Some((ts, val)) = guard.get(id) {
                if ts.elapsed() < USAGE_CACHE_TTL {
                    return val.clone();
                }
            }
        }
    }
    let fresh = match id {
        "codex" => query_codex_usage(),
        "claude_code" => query_claude_usage(),
        "antigravity" => query_antigravity_usage(available),
        "opencode" => query_opencode_usage(available),
        _ => json!({"available": false, "queried_at_ms": now_ms()}),
    };
    if let Ok(mut guard) = usage_cache().lock() {
        guard.insert(id.to_string(), (Instant::now(), fresh.clone()));
    }
    fresh
}

pub(crate) fn query_usage(backend_id: Option<&str>, force_refresh: bool) -> Vec<Value> {
    let backends = inventory(false);
    let mut out = Vec::new();
    for b in backends {
        let id = b["id"].as_str().unwrap_or("");
        if id == "nola" {
            continue;
        }
        if let Some(filter) = backend_id {
            if filter != id {
                continue;
            }
        }
        let available = b["available"].as_bool().unwrap_or(false);
        let usage = cached_usage(id, available, force_refresh);
        out.push(json!({
            "id": id,
            "display_name": b["display_name"],
            "available": available,
            "usage_quota": usage
        }));
    }
    out
}

pub(crate) fn inventory(experts_only: bool) -> Vec<Value> {
    inventory_with_usage(experts_only, false)
}

pub(crate) fn inventory_with_usage(experts_only: bool, include_usage: bool) -> Vec<Value> {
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
    for (id, display_name, bin) in [
        ("codex", "Codex", "codex"),
        ("claude_code", "Claude Code", "claude"),
        ("antigravity", "Antigravity", "agy"),
        ("opencode", "OpenCode", "opencode"),
    ] {
        if experts_only && id != "codex" {
            continue;
        }
        let found = if id == "antigravity" {
            std::env::var("NOLA_AGY_BIN")
                .ok()
                .and_then(|p| find_binary_on_path(&p))
                .or_else(|| find_binary_on_path(bin))
        } else {
            find_binary_on_path(bin)
        };
        let available = found.is_some();
        let diagnostic = if available {
            Value::Null
        } else {
            json!(format!("{bin} binary not found on PATH"))
        };
        let models = if available && id == "codex" {
            codex_catalog()
        } else {
            json!([])
        };
        let mut entry = json!({
            "id": id,
            "display_name": display_name,
            "availability": if available { "available" } else { "unavailable" },
            "available": available,
            "version": Value::Null,
            "diagnostic": diagnostic,
            "models": models,
            "default_model_id": Value::Null,
            "capabilities": {
                "supports_permission_bridge": id == "codex",
                "supports_cancel": matches!(id, "codex" | "antigravity")
            }
        });
        if include_usage {
            entry["usage_quota"] = cached_usage(id, available, false);
        }
        backends.push(entry);
    }
    backends
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
