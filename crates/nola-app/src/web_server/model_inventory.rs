// SPDX-License-Identifier: Apache-2.0
//! Model endpoint discovery, credential inventory, and managed local model file lifecycle.

use crate::json_args::{JsonValueExt};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nola_llm::is_loopback_url;
use nola_modules::{LocalModelProcessManager, ModulesSuite};
use nola_store::{Store, Vault};
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};

use crate::config::{
    connection_has_api_key, default_home_dir, load_active_config, resolve_vault_path_for_store,
    ConnectionConfig,
};
use crate::web_api::{build_model_profiles_response, infer_model_capabilities};

use super::network_guard::{is_local_or_lan_url, validate_configured_endpoint_url};

pub(super) fn resolve_connection_api_key(conn: &ConnectionConfig) -> Option<String> {
    conn.api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|k| std::env::var(k).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            conn.api_key.as_deref().and_then(|raw| {
                if let Some(env_name) = raw.trim().strip_prefix("env:") {
                    std::env::var(env_name.trim())
                        .ok()
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                } else {
                    let trimmed = raw.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                }
            })
        })
}

pub(super) fn discover_endpoint_models(conn: &ConnectionConfig) -> Result<Vec<String>, String> {
    let base = conn.endpoint.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("endpoint URL is empty".to_string());
    }
    let proto = conn
        .protocol
        .as_deref()
        .unwrap_or("openai_chat")
        .trim()
        .to_ascii_lowercase();
    let is_anthropic = matches!(proto.as_str(), "anthropic" | "anthropic_messages");
    let is_gemini = matches!(proto.as_str(), "gemini" | "google_gemini");

    let url = if base.ends_with("/models") {
        base.to_string()
    } else if is_anthropic {
        if base.ends_with("/v1") || base.contains("/v1/") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    } else if is_gemini {
        if base.ends_with("/v1beta") || base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1beta/models")
        }
    } else {
        format!("{base}/models")
    };

    let (validated_url, pinned_addrs) = validate_configured_endpoint_url(&url)?;

    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if is_local_or_lan_url(&url) {
        builder = builder.no_proxy();
    }
    if let Some(host) = validated_url.host_str() {
        let clean_host = host.trim_start_matches('[').trim_end_matches(']');
        if !pinned_addrs.is_empty() && clean_host.parse::<std::net::IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(host, &pinned_addrs);
        }
    }
    let client = builder
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;

    let mut rb = client.get(&url);
    if let Some(key) = resolve_connection_api_key(conn) {
        if is_anthropic {
            rb = rb
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        } else if is_gemini {
            rb = rb.header("x-goog-api-key", key);
        } else {
            rb = rb.bearer_auth(key);
        }
    } else if is_anthropic {
        rb = rb.header("anthropic-version", "2023-06-01");
    }

    let resp = rb
        .send()
        .map_err(|e| format!("failed to reach {url}: {e}"))?;
    let status = resp.status();
    let body_text = resp
        .text()
        .map_err(|e| format!("failed to read discovery response from {url}: {e}"))?;
    if !status.is_success() {
        let snippet: String = body_text.trim().chars().take(240).collect();
        return Err(if snippet.is_empty() {
            format!("upstream returned HTTP {}", status.as_u16())
        } else {
            format!("upstream returned HTTP {}: {snippet}", status.as_u16())
        });
    }

    let val: Value =
        serde_json::from_str(&body_text).map_err(|e| format!("invalid JSON from {url}: {e}"))?;
    let wire_proto = conn
        .protocol
        .as_deref()
        .or(conn.provider.as_deref())
        .unwrap_or("chat_completions");
    crate::model_catalog::ingest_provider_models_json(
        &conn.endpoint,
        wire_proto,
        body_text.as_bytes(),
    );

    let mut models: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = val.arr_any(&["data"]) {
        for item in arr {
            if let Some(id) = item.str_non_empty(&["id", "name"])
            {
                let clean = id.strip_prefix("models/").unwrap_or(id).to_string();
                if seen.insert(clean.clone()) {
                    models.push(clean);
                }
            }
        }
    }
    if let Some(arr) = val.arr_any(&["models"]) {
        for item in arr {
            if let Some(raw_name) = item.str_non_empty(&["name", "id"])
            {
                let clean = raw_name
                    .strip_prefix("models/")
                    .unwrap_or(raw_name)
                    .to_string();
                if seen.insert(clean.clone()) {
                    models.push(clean);
                }
            }
        }
    }
    Ok(models)
}

pub(super) fn bump_endpoint_credential_revision(store: &Store, ep_id: &str) -> i64 {
    let key = format!("endpoint_cred_rev:{ep_id}");
    let prev = store
        .get_kv(&key)
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let next = prev + 1;
    let _ = store.set_kv(&key, &json!(next));
    next
}

pub(super) fn build_endpoint_credential_response(store: &Store, ep_id: &str) -> Option<Value> {
    let cfg = load_active_config(store);
    let conn = cfg.llm.connections.iter().find(|c| c.id == ep_id)?;
    let wire_proto = match conn.protocol.as_deref().unwrap_or("chat_completions") {
        "anthropic" | "anthropic_messages" => "anthropic",
        "responses" | "openai_responses" => "responses",
        "siwc_responses" => "siwc_responses",
        "gemini" | "google_gemini" => "gemini",
        _ => "chat_completions",
    };
    let configured = connection_has_api_key(conn);
    let rev = store
        .get_kv(&format!("endpoint_cred_rev:{ep_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let mut expected_revs = serde_json::Map::new();
    let profiles_resp = build_model_profiles_response(store);
    if let Some(arr) = profiles_resp.arr_any(&["profiles"]) {
        for p in arr {
            if p.pointer("/endpoint/id").and_then(|v| v.as_str()) == Some(ep_id) {
                if let Some(pid) = p.str_any(&["id"]) {
                    let prev = p.i64_any(&["revision"])
                        .unwrap_or(1)
                        .max(0);
                    expected_revs.insert(pid.to_string(), json!(prev));
                }
            }
        }
    }
    if expected_revs.is_empty() {
        expected_revs.insert(ep_id.to_string(), json!(1));
    }
    Some(json!({
        "ok": true,
        "endpointID": ep_id,
        "endpointId": ep_id,
        "baseURL": conn.endpoint,
        "wireProtocol": wire_proto,
        "hasCredential": configured,
        "credentialRevision": rev,
        "expectedRevisions": Value::Object(expected_revs),
        "configured": configured,
        "hasApiKey": configured
    }))
}

pub(super) fn managed_local_models_dir() -> PathBuf {
    for key in ["NOLA_MODELS_ROOT", "NOLA_MODELS_DIR"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    if let Ok(nola_home) = std::env::var("NOLA_HOME") {
        let trimmed = nola_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("models");
        }
    }
    default_home_dir().join(".nola/models")
}

#[cfg(test)]
pub(super) fn confined_local_model_dest_path(
    requested_dest: Option<&str>,
    fallback_name: &str,
) -> PathBuf {
    confined_local_model_dest_path_scoped(requested_dest, None, None, fallback_name)
}

pub(super) fn confined_local_model_dest_path_scoped(
    requested_dest: Option<&str>,
    source: Option<&str>,
    repo: Option<&str>,
    fallback_name: &str,
) -> PathBuf {
    let sanitize_name = |raw: &str| -> String {
        let cleaned: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        cleaned.trim_matches('.').to_string()
    };
    // Always ignore arbitrary directory components / absolute paths supplied by HTTP callers;
    // extract at most a sanitized basename inside the managed models directory.
    let from_req = requested_dest
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Path::new(s).file_name().and_then(|n| n.to_str()))
        .map(sanitize_name)
        .filter(|s| !s.is_empty() && s != "." && s != "..");
    let base_name = from_req
        .or_else(|| {
            let s = sanitize_name(fallback_name);
            (!s.is_empty() && s != "." && s != "..").then_some(s)
        })
        .unwrap_or_else(|| format!("model-{}.gguf", &new_id()[..8]));
    let mut prefix_parts = Vec::new();
    if let Some(src) = source.map(str::trim).filter(|s| !s.is_empty()) {
        let s = sanitize_name(src);
        if !s.is_empty() && s != "." && s != ".." {
            prefix_parts.push(s);
        }
    }
    if let Some(rp) = repo.map(str::trim).filter(|s| !s.is_empty()) {
        let s = sanitize_name(rp);
        if !s.is_empty() && s != "." && s != ".." && !base_name.starts_with(&s) {
            prefix_parts.push(s);
        }
    }
    let final_name = if prefix_parts.is_empty() {
        base_name
    } else {
        format!("{}__{}", prefix_parts.join("__"), base_name)
    };
    managed_local_models_dir().join(final_name)
}

pub(super) fn build_local_model_download_url(
    source: &str,
    repo: &str,
    file_name: Option<&str>,
) -> Option<String> {
    if repo.trim().is_empty() {
        return None;
    }
    let fname = file_name.unwrap_or("model.gguf").trim_start_matches('/');
    let clean_repo = repo.trim_matches('/');
    if source.eq_ignore_ascii_case("modelscope") {
        let ms_base = std::env::var("NOLA_MODELSCOPE_MIRROR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://modelscope.cn".to_string());
        Some(format!(
            "{}/models/{}/resolve/master/{}",
            ms_base.trim_end_matches('/'),
            clean_repo,
            fname
        ))
    } else {
        let mirror = std::env::var("NOLA_HF_MIRROR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://huggingface.co".to_string());
        Some(format!(
            "{}/{}/resolve/main/{}",
            mirror.trim_end_matches('/'),
            clean_repo,
            fname
        ))
    }
}

pub(super) fn enrich_download_status_json(store: &Store, status: &mut Value) {
    let meta = store.get_kv("local_model_download_meta").ok().flatten();
    if let Some(obj) = status.as_object_mut() {
        if !obj.contains_key("id") {
            let id_val = obj
                .get("downloadId")
                .cloned()
                .or_else(|| meta.as_ref().and_then(|m| m.get("id").cloned()))
                .unwrap_or(Value::Null);
            obj.insert("id".into(), id_val);
        }
        if !obj.contains_key("repository") {
            let repo_val = meta
                .as_ref()
                .and_then(|m| m.get("repository").cloned())
                .unwrap_or_else(|| json!(""));
            obj.insert("repository".into(), repo_val);
        }
        if !obj.contains_key("source") {
            let src_val = meta
                .as_ref()
                .and_then(|m| m.get("source").cloned())
                .unwrap_or_else(|| json!("huggingface"));
            obj.insert("source".into(), src_val);
        }
        if obj.get("totalBytes").is_none() || obj.get("totalBytes") == Some(&Value::Null) {
            obj.insert("totalBytes".into(), json!(0));
        }
    }
}

pub(super) fn build_vllm_recommend_candidates(hardware: &Value) -> Vec<Value> {
    let unified = hardware.bool_any(&["unifiedMemory"])
        .unwrap_or(false);
    let budget_bytes = if unified {
        hardware.u64_any(&["memoryBytes"])
    } else {
        hardware.u64_any(&["gpuMemoryBytes"])
            .or_else(|| hardware.u64_any(&["memoryBytes"]))
    }
    .unwrap_or(16 * 1024 * 1024 * 1024);
    let device = if unified {
        "unified"
    } else if hardware.u64_any(&["gpuMemoryBytes"])
        .is_some()
    {
        "gpu"
    } else {
        "cpu"
    };
    let catalog = [
        (
            "Qwen/Qwen2.5-Coder-3B-Instruct",
            "model.safetensors",
            6_200_000_000u64,
            7_500_000_000u64,
            32_768u64,
        ),
        (
            "Qwen/Qwen2.5-Coder-7B-Instruct",
            "model.safetensors",
            14_800_000_000u64,
            16_500_000_000u64,
            32_768u64,
        ),
        (
            "Qwen/Qwen3-8B",
            "model.safetensors",
            16_200_000_000u64,
            18_000_000_000u64,
            131_072u64,
        ),
    ];
    let max_fit = (budget_bytes as f64 * 0.9) as u64;
    let mut out: Vec<Value> = catalog
        .iter()
        .filter(|(_, _, _, est_mem, _)| *est_mem <= max_fit || *est_mem <= 8_000_000_000)
        .map(|(repo, variant, dl_bytes, est_mem, ctx)| {
            json!({
                "repository": repo,
                "revision": "main",
                "variant": variant,
                "quantized": false,
                "downloadBytes": dl_bytes,
                "estimatedMemoryBytes": est_mem,
                "contextTokens": ctx,
                "nativeContextTokens": ctx,
                "contextLimitReason": if *ctx >= 131_072 { "target_met" } else { "native_limit" },
                "plan": {
                    "engine": "vllm",
                    "repository": repo,
                    "variant": variant,
                    "quantized": false,
                    "device": device,
                    "files": [{ "path": variant, "bytes": dl_bytes }]
                }
            })
        })
        .collect();
    out.reverse();
    out
}

pub(super) fn build_model_connections_inventory(store: &Store, suite: &ModulesSuite) -> Value {
    let cfg = load_active_config(store);
    let default_sel = cfg.llm.default_model.as_ref();
    let mut connections: Vec<Value> = Vec::new();
    let mut selections: Vec<Value> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let now = now_ms();

    let model_conn_records: BTreeMap<String, Value> = suite
        .list_records::<Value>("model_connection")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|rec| {
            let id = rec
                .get("id")
                .or_else(|| rec.pointer("/connection/id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            Some((id, rec))
        })
        .collect();

    let vault_opt = Vault::open(resolve_vault_path_for_store(store)).ok();

    for conn in &cfg.llm.connections {
        seen_ids.insert(conn.id.clone());
        let rec_opt = model_conn_records.get(&conn.id);
        let wire_proto = match conn.protocol.as_deref().unwrap_or("chat_completions") {
            "anthropic" | "anthropic_messages" => "anthropic",
            "responses" | "openai_responses" => "responses",
            "siwc_responses" => "siwc_responses",
            "gemini" | "google_gemini" => "gemini",
            _ => "chat_completions",
        };
        let configured = connection_has_api_key(conn);
        let saved_sel_enabled: Option<HashSet<String>> = store
            .get_kv(&format!("model_conn_selections:{}", conn.id))
            .ok()
            .flatten()
            .and_then(|v| v.arr_any(&["enabled"]).cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            });
        let mut catalog_models: Vec<Value> = Vec::new();
        let mut seen_models: HashSet<String> = HashSet::new();
        let mut capability_assessments: Vec<Value> = Vec::new();
        let mut seen_assess: HashSet<String> = HashSet::new();
        for m in &conn.models {
            seen_models.insert(m.id.clone());
            let mut caps = infer_model_capabilities(&m.id, m.capabilities.as_ref());
            let (resolved_reasoning, resolved_reasoning_levels) =
                crate::model_catalog::resolve_reasoning_capability(
                    m.capabilities.as_ref(),
                    &conn.endpoint,
                    &m.id,
                    caps.reasoning,
                    &caps.supported_reasoning_levels,
                    false,
                );
            caps.reasoning = resolved_reasoning;
            caps.stream_reasoning = resolved_reasoning;
            caps.supports_reasoning_summary = resolved_reasoning;
            caps.supported_reasoning_levels = resolved_reasoning_levels;
            let mut modalities = vec!["text".to_string()];
            if caps.image_input {
                modalities.push("image".to_string());
            }
            let catalog_key = format!("{wire_proto}:{}", m.id);
            let is_enabled = match saved_sel_enabled.as_ref() {
                Some(set) => set.contains(&catalog_key) || set.contains(&m.id),
                None => true,
            };
            let is_selected = is_enabled
                && default_sel
                    .map(|d| d.connection == conn.id && d.model == m.id)
                    .unwrap_or(false);
            selections.push(json!({
                "connection_id": conn.id,
                "catalog_key": catalog_key,
                "enabled": is_enabled,
                "selected": is_selected
            }));
            catalog_models.push(json!({
                "model_id": m.id,
                "display_name": m.id,
                "protocol": wire_proto,
                "context_window": m.context_window,
                "modalities": modalities,
                "reasoning_levels": caps.supported_reasoning_levels,
                "summary_supported": caps.supports_reasoning_summary
            }));
            let override_kv = store
                .get_kv(&format!("model_cap_override:{}:{}", conn.id, m.id))
                .ok()
                .flatten()
                .filter(|v| v.is_object());
            let probe_kv = store
                .get_kv(&format!("model_cap_probe:{}:{}", conn.id, m.id))
                .ok()
                .flatten()
                .filter(|v| v.is_object());
            let user_override = override_kv
                .as_ref()
                .and_then(|v| v.get("user_override"))
                .cloned()
                .filter(|v| !v.is_null());
            let evidence = probe_kv
                .as_ref()
                .and_then(|v| v.get("evidence"))
                .cloned()
                .filter(|v| !v.is_null());
            if user_override.is_some() || evidence.is_some() {
                let assess_proto = override_kv
                    .as_ref()
                    .and_then(|v| v.str_any(&["protocol"]))
                    .or_else(|| {
                        probe_kv
                            .as_ref()
                            .and_then(|v| v.str_any(&["protocol"]))
                    })
                    .unwrap_or(wire_proto);
                seen_assess.insert(format!("{assess_proto}:{}", m.id));
                capability_assessments.push(json!({
                    "model_id": m.id,
                    "protocol": assess_proto,
                    "evidence": evidence.unwrap_or(Value::Null),
                    "user_override": user_override.unwrap_or(Value::Null)
                }));
            }
        }
        // Merge any additional catalog models or assessments stored on the `model_connection` record.
        if let Some(rec) = rec_opt {
            if let Some(rec_models) = rec
                .pointer("/catalog/models")
                .or_else(|| rec.get("models"))
                .and_then(|v| v.as_array())
            {
                for rm in rec_models {
                    let Some(mid) = rm.str_any(&["model_id", "id"])
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if !seen_models.insert(mid.to_string()) {
                        continue;
                    }
                    let m_proto = rm.str_any(&["protocol"])
                        .unwrap_or(wire_proto);
                    let ckey = format!("{m_proto}:{mid}");
                    let is_enabled = match saved_sel_enabled.as_ref() {
                        Some(set) => set.contains(&ckey) || set.contains(mid),
                        None => false,
                    };
                    selections.push(json!({
                        "connection_id": conn.id,
                        "catalog_key": ckey,
                        "enabled": is_enabled,
                        "selected": false
                    }));
                    catalog_models.push(rm.clone());
                }
            }
            if let Some(rec_assess) = rec
                .get("capability_assessments")
                .or_else(|| rec.pointer("/document/capability_assessments"))
                .and_then(|v| v.as_array())
            {
                for a in rec_assess {
                    let mid = a.str_or(&["model_id"], "");
                    let proto = a.str_any(&["protocol"])
                        .unwrap_or(wire_proto);
                    if !mid.is_empty() && seen_assess.insert(format!("{proto}:{mid}")) {
                        capability_assessments.push(a.clone());
                    }
                }
            }
        }
        let rec_rev = rec_opt
            .and_then(|r| r.i64_any(&["revision"]))
            .unwrap_or(1);
        let rec_display = rec_opt
            .and_then(|r| {
                r.get("display_name")
                    .or_else(|| r.pointer("/connection/display_name"))
                    .and_then(|v| v.as_str())
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&conn.id);
        let rec_source = rec_opt
            .and_then(|r| {
                r.get("source")
                    .or_else(|| r.pointer("/connection/source"))
                    .and_then(|v| v.as_str())
            })
            .or(conn.provider.as_deref())
            .unwrap_or("config");
        let rec_source_id = rec_opt
            .and_then(|r| {
                r.get("source_id")
                    .or_else(|| r.pointer("/connection/source_id"))
                    .cloned()
            })
            .unwrap_or(Value::Null);
        let rec_account_id = rec_opt
            .and_then(|r| {
                r.get("account_id")
                    .or_else(|| r.pointer("/connection/account_id"))
                    .cloned()
            })
            .unwrap_or(Value::Null);
        let rec_enabled = rec_opt
            .and_then(|r| {
                r.get("enabled")
                    .or_else(|| r.pointer("/connection/enabled"))
                    .and_then(|v| v.as_bool())
            })
            .unwrap_or(true);
        let observed_at_ms = rec_opt
            .and_then(|r| {
                r.pointer("/catalog/observed_at_ms")
                    .and_then(|v| v.as_i64())
            })
            .unwrap_or(now);

        let mut bindings = serde_json::Map::new();
        if configured {
            bindings.insert(wire_proto.to_string(), json!("vault"));
        } else if is_loopback_url(&conn.endpoint) {
            bindings.insert(wire_proto.to_string(), json!("none"));
        }
        connections.push(json!({
            "revision": rec_rev,
            "hasApiKey": configured,
            "probe_credential_bindings": Value::Object(bindings),
            "document": {
                "format_version": 1,
                "connection": {
                    "id": conn.id,
                    "display_name": rec_display,
                    "base_url": conn.endpoint,
                    "protocols": [wire_proto],
                    "source": rec_source,
                    "source_id": rec_source_id,
                    "account_id": rec_account_id,
                    "enabled": rec_enabled
                },
                "catalog": {
                    "observed_at_ms": observed_at_ms,
                    "models": catalog_models
                },
                "capability_assessments": capability_assessments
            }
        }));
    }

    for (id, rec) in &model_conn_records {
        if seen_ids.contains(id) {
            continue;
        }
        let base_url = rec.val_any(&["base_url", "endpoint"])
            .or_else(|| rec.pointer("/connection/base_url"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let protocols: Vec<String> = rec
            .get("protocols")
            .or_else(|| rec.pointer("/connection/protocols"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                vec![rec.str_or(&["protocol"], "chat_completions")
                    .to_string()]
            });
        let primary_proto = protocols
            .first()
            .map(String::as_str)
            .unwrap_or("chat_completions");
        let revision = rec.i64_any(&["revision"]).unwrap_or(1);
        let account_id_val = rec
            .get("account_id")
            .or_else(|| rec.pointer("/connection/account_id"))
            .cloned()
            .unwrap_or(Value::Null);
        let account_id_str = account_id_val.as_str().filter(|s| !s.trim().is_empty());
        let source_str = rec
            .get("source")
            .or_else(|| rec.pointer("/connection/source"))
            .and_then(|v| v.as_str())
            .unwrap_or("custom");
        let source_id_val = rec
            .get("source_id")
            .or_else(|| rec.pointer("/connection/source_id"))
            .cloned()
            .unwrap_or(Value::Null);
        let display_name = rec
            .get("display_name")
            .or_else(|| rec.pointer("/connection/display_name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id);
        let enabled = rec
            .get("enabled")
            .or_else(|| rec.pointer("/connection/enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let observed_at_ms = rec
            .pointer("/catalog/observed_at_ms")
            .and_then(|v| v.as_i64())
            .unwrap_or(now);

        let saved_sel_enabled: Option<HashSet<String>> = store
            .get_kv(&format!("model_conn_selections:{id}"))
            .ok()
            .flatten()
            .and_then(|v| v.arr_any(&["enabled"]).cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            });

        let mut catalog_models: Vec<Value> = Vec::new();
        let mut capability_assessments: Vec<Value> = rec
            .get("capability_assessments")
            .or_else(|| rec.pointer("/document/capability_assessments"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut seen_assess: HashSet<String> = capability_assessments
            .iter()
            .filter_map(|a| {
                let mid = a.str_any(&["model_id"])?;
                let p = a.str_any(&["protocol"])
                    .unwrap_or(primary_proto);
                Some(format!("{p}:{mid}"))
            })
            .collect();

        if let Some(raw_models) = rec
            .pointer("/catalog/models")
            .or_else(|| rec.get("models"))
            .and_then(|v| v.as_array())
        {
            for rm in raw_models {
                let Some(mid) = rm.str_any(&["model_id", "id"])
                    .or_else(|| rm.as_str())
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let m_proto = rm.str_any(&["protocol"])
                    .unwrap_or(primary_proto);
                let caps = infer_model_capabilities(mid, None);
                let mut modalities = vec!["text".to_string()];
                if caps.image_input {
                    modalities.push("image".to_string());
                }
                let catalog_key = format!("{m_proto}:{mid}");
                let is_enabled = match saved_sel_enabled.as_ref() {
                    Some(set) => set.contains(&catalog_key) || set.contains(mid),
                    None => true,
                };
                let is_selected = is_enabled
                    && default_sel
                        .map(|d| d.connection == *id && d.model == mid)
                        .unwrap_or(false);
                selections.push(json!({
                    "connection_id": id,
                    "catalog_key": catalog_key,
                    "enabled": is_enabled,
                    "selected": is_selected
                }));
                let normalized_model = if rm.is_object() {
                    let mut mobj = rm.as_object().cloned().unwrap_or_default();
                    mobj.entry("model_id".to_string())
                        .or_insert_with(|| json!(mid));
                    mobj.entry("display_name".to_string())
                        .or_insert_with(|| json!(mid));
                    mobj.entry("protocol".to_string())
                        .or_insert_with(|| json!(m_proto));
                    mobj.entry("context_window".to_string())
                        .or_insert(Value::Null);
                    mobj.entry("modalities".to_string())
                        .or_insert_with(|| json!(modalities));
                    mobj.entry("reasoning_levels".to_string())
                        .or_insert_with(|| json!(caps.supported_reasoning_levels));
                    Value::Object(mobj)
                } else {
                    json!({
                        "model_id": mid,
                        "display_name": mid,
                        "protocol": m_proto,
                        "context_window": Value::Null,
                        "modalities": modalities,
                        "reasoning_levels": caps.supported_reasoning_levels,
                        "summary_supported": caps.supports_reasoning_summary
                    })
                };
                catalog_models.push(normalized_model);

                let override_kv = store
                    .get_kv(&format!("model_cap_override:{id}:{mid}"))
                    .ok()
                    .flatten()
                    .filter(|v| v.is_object());
                let probe_kv = store
                    .get_kv(&format!("model_cap_probe:{id}:{mid}"))
                    .ok()
                    .flatten()
                    .filter(|v| v.is_object());
                let user_override = override_kv
                    .as_ref()
                    .and_then(|v| v.get("user_override"))
                    .cloned()
                    .filter(|v| !v.is_null());
                let evidence = probe_kv
                    .as_ref()
                    .and_then(|v| v.get("evidence"))
                    .cloned()
                    .filter(|v| !v.is_null());
                if (user_override.is_some() || evidence.is_some())
                    && seen_assess.insert(format!("{m_proto}:{mid}"))
                {
                    capability_assessments.push(json!({
                        "model_id": mid,
                        "protocol": m_proto,
                        "evidence": evidence.unwrap_or(Value::Null),
                        "user_override": user_override.unwrap_or(Value::Null)
                    }));
                }
            }
        }

        let has_vault_key = vault_opt.as_ref().is_some_and(|v| {
            v.get_secret(&crate::config::vault_secret_key(id))
                .ok()
                .flatten()
                .is_some_and(|s| !s.trim().is_empty())
                || account_id_str.is_some_and(|aid| {
                    v.get_secret(&format!("model_account_secret:{aid}"))
                        .ok()
                        .flatten()
                        .is_some_and(|s| !s.trim().is_empty())
                        || v.get_secret(&format!("source_account_token:{aid}"))
                            .ok()
                            .flatten()
                            .is_some_and(|s| !s.trim().is_empty())
                })
        });
        let mut rec_bindings = serde_json::Map::new();
        for p in &protocols {
            if has_vault_key {
                rec_bindings.insert(p.clone(), json!("vault"));
            } else if is_loopback_url(base_url) {
                rec_bindings.insert(p.clone(), json!("none"));
            }
        }
        connections.push(json!({
            "revision": revision,
            "hasApiKey": has_vault_key,
            "probe_credential_bindings": Value::Object(rec_bindings),
            "document": {
                "format_version": 1,
                "connection": {
                    "id": id,
                    "display_name": display_name,
                    "base_url": base_url,
                    "protocols": protocols,
                    "source": source_str,
                    "source_id": source_id_val,
                    "account_id": account_id_val,
                    "enabled": enabled
                },
                "catalog": {
                    "observed_at_ms": observed_at_ms,
                    "models": catalog_models
                },
                "capability_assessments": capability_assessments
            }
        }));
    }

    let mut accounts: Vec<Value> = Vec::new();
    let mut seen_account_ids: HashSet<String> = HashSet::new();
    for kind in ["model_account", "source_account"] {
        for rec in suite.list_records::<Value>(kind).unwrap_or_default() {
            let Some(id) = rec.str_non_empty(&["id", "account_id"])
            else {
                continue;
            };
            if !seen_account_ids.insert(id.to_string()) {
                continue;
            }
            let rev = rec.i64_any(&["revision"]).unwrap_or(1);
            let display_name = rec.str_any(&["display_name", "name"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id);
            let source = rec.str_or(&["source", "provider"], "custom");
            accounts.push(json!({
                "revision": rev,
                "account": {
                    "id": id,
                    "display_name": display_name,
                    "source": source,
                    "state": rec.str_or(&["state"], "connected")
                }
            }));
        }
    }

    json!({
        "connections": connections,
        "accounts": accounts,
        "selections": selections
    })
}

pub(super) fn remove_managed_local_model_files(path_str: &str, models_dir: &Path) {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(canon_models_dir) = fs::canonicalize(models_dir) else {
        return;
    };
    let candidates = [
        PathBuf::from(trimmed),
        PathBuf::from(format!("{trimmed}.part")),
    ];
    for candidate in candidates {
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(parent) = candidate.parent() else {
            continue;
        };
        let Ok(canon_parent) = fs::canonicalize(parent) else {
            continue;
        };
        if !canon_parent.starts_with(&canon_models_dir) {
            continue;
        }
        let Ok(canon_file) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon_file.starts_with(&canon_models_dir) {
            continue;
        }
        let _ = fs::remove_file(&candidate);
    }
}

pub(super) fn delete_local_model_installation(
    store: &Store,
    suite: &ModulesSuite,
    id: &str,
    models_dir: &Path,
) -> bool {
    let _ = LocalModelProcessManager::global().stop_local_model(id);
    if let Ok(Some(rec)) = suite.get_record::<Value>("local_model", id) {
        if let Some(path_str) = rec.str_any(&["path"]) {
            remove_managed_local_model_files(path_str, models_dir);
        }
    }
    let deleted = suite.delete_record("local_model", id).unwrap_or(false);
    let conn_id = format!("local:{id}");
    let mut cfg = load_active_config(store);
    let before_len = cfg.llm.connections.len();
    cfg.llm.connections.retain(|c| c.id != conn_id);
    let mut cfg_changed = cfg.llm.connections.len() != before_len;
    if cfg
        .llm
        .default_model
        .as_ref()
        .is_some_and(|d| d.connection == conn_id)
    {
        cfg.llm.default_model = None;
        cfg_changed = true;
    }
    if cfg_changed {
        let _ = crate::config::save_applied_config(store, &cfg);
    }
    crate::web_api::sync_web_model_profiles_cache(store);
    deleted
}

pub(super) fn update_local_model_configuration(
    suite: &ModulesSuite,
    id: &str,
    body: &Value,
) -> Result<Value, (u16, Value)> {
    let Some(mut existing) = suite.get_record::<Value>("local_model", id).ok().flatten() else {
        return Err((
            404,
            json!({
                "ok": false,
                "error": "not_found",
                "message": format!("local model '{id}' not found")
            }),
        ));
    };
    let prev_rev = existing.i64_any(&["configurationRevision"])
        .unwrap_or(1);
    let expected_rev = body.i64_any(&["expectedRevision", "expected_revision"]);
    if let Some(exp) = expected_rev {
        if exp != prev_rev {
            return Err((
                409,
                json!({
                    "ok": false,
                    "error": "revision_conflict",
                    "expectedRevision": exp,
                    "actualRevision": prev_rev
                }),
            ));
        }
    }
    if let (Some(dst), Some(src)) = (existing.as_object_mut(), body.as_object()) {
        for (k, v) in src {
            if k != "expectedRevision"
                && k != "expected_revision"
                && k != "configurationRevision"
            {
                dst.insert(k.clone(), v.clone());
            }
        }
        dst.insert("id".into(), json!(id));
        dst.insert("configurationRevision".into(), json!(prev_rev + 1));
        dst.insert("updated_at_ms".into(), json!(now_ms()));
    }
    suite
        .upsert_record("local_model", id, &existing)
        .map_err(|e| (500, json!({"error": e.to_string()})))?;
    Ok(existing)
}

pub(super) fn apply_local_parameters_to_model_entry(
    entry: &mut crate::config::ModelEntry,
    params: Option<&Value>,
) {
    let Some(p) = params.and_then(|v| v.as_object()) else {
        return;
    };
    if let Some(ctx) = p
        .get("contextTokens")
        .or_else(|| p.get("maxContextLength"))
        .or_else(|| p.get("context_window"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 512)
    {
        entry.context_window = Some(ctx);
    }
    if let Some(compact) = p
        .get("compactThresholdTokens")
        .or_else(|| p.get("compact_threshold_tokens"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 1_024)
    {
        entry.compact_threshold_tokens = Some(compact);
    }
    if let Some(temp) = p.get("temperature").and_then(|v| v.as_f64()) {
        entry.temperature = Some(temp);
    }
    if let Some(top_p) = p
        .get("topP")
        .or_else(|| p.get("top_p"))
        .and_then(|v| v.as_f64())
    {
        entry.top_p = Some(top_p);
    }
    if let Some(top_k) = p
        .get("topK")
        .or_else(|| p.get("top_k"))
        .and_then(|v| v.as_u64())
    {
        entry.top_k = Some(top_k as u32);
    }
}

pub(super) fn sync_local_model_config_to_applied_config(
    store: &Store,
    id: &str,
    record: &Value,
) {
    let conn_id = format!("local:{id}");
    let mut cfg = load_active_config(store);
    let params = record.get("parameters");
    let mut changed = false;
    if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
        for m in &mut conn.models {
            apply_local_parameters_to_model_entry(m, params);
            changed = true;
        }
    }
    if changed {
        let _ = crate::config::save_applied_config(store, &cfg);
        crate::web_api::sync_web_model_profiles_cache(store);
    }
}
