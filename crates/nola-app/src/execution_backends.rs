// SPDX-License-Identifier: Apache-2.0
//! Host execution backend discovery for CLI inventory and client expert settings.
use nola_modules::local_models_plugins::find_binary_on_path;
use serde_json::{json, Value};

fn codex_catalog() -> Value {
    let home = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|p| std::path::PathBuf::from(p).join(".codex"))
        });
    let cache = home
        .and_then(|p| std::fs::File::open(p.join("models_cache.json")).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok());
    let models: Vec<Value> = cache.as_ref().and_then(|v| v["models"].as_array())
        .into_iter().flatten().filter(|v| v["visibility"] == "list")
        .filter_map(|v| Some(json!({
            "id":v["slug"].as_str()?, "display_name":v["display_name"].as_str().or(v["slug"].as_str())?,
            "is_default":false, "supports_reasoning":v["supported_reasoning_levels"].as_array().is_some_and(|a| !a.is_empty()),
            "context_window":v["context_window"].as_u64()
        }))).collect();
    json!(models)
}

pub(crate) fn inventory(experts_only: bool) -> Vec<Value> {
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
        backends.push(json!({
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
        }));
    }
    backends
}
