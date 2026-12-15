// SPDX-License-Identifier: Apache-2.0
//! Transport-agnostic local model lifecycle, discovery, download planning,
//! process startup, parameter sync, and installation management.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use nola_modules::local_models_plugins::{
    current_engine_setup_status, effective_default_local_context, effective_min_local_context,
    probe_engine_status, probe_hardware, recommend_local_models_for_source,
    recommend_vllm_models_for_source, resolve_hub_gguf_candidates_with_base, search_hub_models,
    LocalModelProcessManager, ModelDownloadManager, ModelDownloadPlan,
    DEFAULT_LOCAL_CONTEXT_TOKENS, MIN_LOCAL_CONTEXT_TOKENS,
};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};

use crate::config::{
    default_home_dir, load_active_config, save_applied_config, ConnectionConfig,
    DefaultModelSelection, ModelEntry,
};
use crate::json_args::JsonValueExt;
use crate::web_api::{build_model_profiles_response, sync_web_model_profiles_cache};

pub fn managed_local_models_dir() -> PathBuf {
    for var in ["NOLA_MODELS_ROOT", "NOLA_LOCAL_MODELS_DIR", "NOLA_MODELS_DIR"] {
        if let Ok(val) = std::env::var(var) {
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

pub fn confined_local_model_dest_path_scoped(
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

pub fn build_local_model_download_url(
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
    } else if source.eq_ignore_ascii_case("hf-mirror") {
        let mirror = std::env::var("NOLA_HF_MIRROR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://hf-mirror.com".to_string());
        Some(format!(
            "{}/{}/resolve/main/{}",
            mirror.trim_end_matches('/'),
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

const KV_DOWNLOAD_META_MAP: &str = "local_model_download_meta_map";

fn lookup_download_meta(store: &Store, download_id: Option<&str>) -> Option<Value> {
    if let Some(dl_id) = download_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(Some(map_val)) = store.get_kv(KV_DOWNLOAD_META_MAP) {
            if let Some(entry) = map_val.as_object().and_then(|m| m.get(dl_id)) {
                return Some(entry.clone());
            }
        }
    }
    store.get_kv("local_model_download_meta").ok().flatten()
}

pub fn enrich_download_status_json(store: &Store, status: &mut Value) {
    let dl_id_lookup = status
        .as_object()
        .and_then(|o| o.get("downloadId").or_else(|| o.get("id")))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let meta = lookup_download_meta(store, dl_id_lookup.as_deref());
    if let Some(obj) = status.as_object_mut() {
        if !obj.contains_key("id") {
            let id_val = obj
                .get("downloadId")
                .cloned()
                .or_else(|| meta.as_ref().and_then(|m| m.get("id").cloned()))
                .unwrap_or(Value::Null);
            obj.insert("id".into(), id_val);
        }
        let repo_empty = obj
            .get("repository")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if repo_empty {
            if let Some(repo_val) = meta
                .as_ref()
                .and_then(|m| m.get("repository"))
                .filter(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                .cloned()
            {
                obj.insert("repository".into(), repo_val);
            } else if !obj.contains_key("repository") {
                obj.insert("repository".into(), json!(""));
            }
        }
        if !obj.contains_key("source") {
            let src_val = meta
                .as_ref()
                .and_then(|m| m.get("source").cloned())
                .unwrap_or_else(|| json!("huggingface"));
            obj.insert("source".into(), src_val);
        }
        if obj.get("totalBytes").is_none() || obj.get("totalBytes") == Some(&Value::Null) {
            let fallback_total = meta
                .as_ref()
                .and_then(|m| m.get("totalBytes"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            obj.insert("totalBytes".into(), json!(fallback_total));
        }
    }
}

/// Canonical search + GGUF metadata resolution shared by WebHost and CLI.
pub fn search_hub_and_resolve_candidates(
    query: &str,
    engine: &str,
    source: &str,
    mirror: Option<&str>,
) -> Result<(Vec<Value>, bool), String> {
    let modelscope_hf_fallback = mirror.is_none() && source.eq_ignore_ascii_case("modelscope");
    let effective_mirror = mirror.or_else(|| {
        if modelscope_hf_fallback {
            Some("https://hf-mirror.com")
        } else {
            None
        }
    });
    let results = search_hub_models(query, engine, effective_mirror)?;
    let has_live = results
        .iter()
        .any(|r| r.bool_any(&["offlineFallback"]) == Some(false));
    let mut resolved = if matches!(
        engine.to_ascii_lowercase().as_str(),
        "llama.cpp" | "llama" | "lmstudio"
    ) {
        let verified = resolve_hub_gguf_candidates_with_base(&results, effective_mirror);
        if !verified.is_empty() {
            verified
        } else {
            results
        }
    } else {
        results
    };
    if modelscope_hf_fallback {
        for item in &mut resolved {
            if let Some(obj) = item.as_object_mut() {
                obj.insert("source".into(), json!("hf-mirror"));
                if let Some(plan_obj) = obj.get_mut("plan").and_then(|v| v.as_object_mut()) {
                    plan_obj.insert("source".into(), json!("hf-mirror"));
                }
            }
        }
    }
    Ok((resolved, has_live))
}

/// Canonical Web/Daemon local model search response payload.
pub fn search_local_models_response(
    query: &str,
    engine: &str,
    source: &str,
    mirror: Option<&str>,
) -> Result<Value, String> {
    let hw = probe_hardware();
    let (resolved_results, has_live) =
        search_hub_and_resolve_candidates(query, engine, source, mirror)?;
    let fallback_source = if mirror.is_none() && source.eq_ignore_ascii_case("modelscope") {
        "hf-mirror"
    } else {
        source
    };
    let device_label = if hw.bool_any(&["unifiedMemory"]) == Some(true) {
        "unified"
    } else {
        "cpu"
    };
    let candidates: Vec<Value> = resolved_results
        .iter()
        .map(|item| {
            let repo = item.str_or(&["repository", "id"], "").to_string();
            let item_source = item
                .str_non_empty(&["source"])
                .unwrap_or(fallback_source)
                .to_string();
            let download_bytes = item.u64_any(&["downloadBytes"]).unwrap_or(0);
            let est_mem = item
                .u64_any(&["estimatedMemoryBytes"])
                .unwrap_or(download_bytes);
            let native_ctx = item
                .u64_any(&["nativeContextTokens"])
                .and_then(|v| u32::try_from(v).ok());
            let ctx_tokens = item
                .u64_any(&["contextTokens"])
                .unwrap_or_else(|| effective_default_local_context(native_ctx) as u64);
            let mut plan = item
                .get("plan")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(pobj) = plan.as_object_mut() {
                pobj.entry("engine".to_string())
                    .or_insert_with(|| json!(engine));
                pobj.entry("source".to_string())
                    .or_insert_with(|| json!(item_source));
                pobj.entry("repository".to_string())
                    .or_insert_with(|| json!(repo));
                pobj.entry("device".to_string())
                    .or_insert_with(|| json!(device_label));
                if let Some(variant) = item.str_any(&["variant"]) {
                    pobj.entry("variant".to_string())
                        .or_insert_with(|| json!(variant));
                }
            }
            let mut cand = item.clone();
            if let Some(obj) = cand.as_object_mut() {
                obj.entry("repository".to_string())
                    .or_insert_with(|| json!(repo));
                obj.entry("source".to_string())
                    .or_insert_with(|| json!(item_source));
                obj.entry("revision".to_string())
                    .or_insert_with(|| json!("main"));
                obj.entry("downloadBytes".to_string())
                    .or_insert_with(|| json!(download_bytes));
                obj.entry("estimatedMemoryBytes".to_string())
                    .or_insert_with(|| json!(est_mem));
                obj.entry("contextTokens".to_string())
                    .or_insert_with(|| json!(ctx_tokens));
                obj.insert("plan".into(), plan);
            }
            cand
        })
        .collect();
    let rec_source = if has_live { "hub" } else { "catalog" };
    Ok(json!({
        "ok": true,
        "query": query,
        "engine": engine,
        "source": fallback_source,
        "hardware": hw,
        "candidates": candidates,
        "results": resolved_results,
        "models": candidates,
        "recommendationSource": rec_source
    }))
}

/// Canonical `GET /api/local-models` snapshot payload.
pub fn list_local_models_snapshot(store: &Store, suite: &ModulesSuite) -> Value {
    let llama_status = probe_engine_status("llama.cpp");
    let vllm_status = probe_engine_status("vllm");
    let llama_ready = llama_status.bool_any(&["ready"]).unwrap_or(false);
    let vllm_ready = vllm_status.bool_any(&["ready"]).unwrap_or(false);
    let hardware = probe_hardware();
    let running = LocalModelProcessManager::global().list_running_models();
    let running_ids: HashSet<String> = running
        .iter()
        .filter_map(|r| r.str_any(&["id"]).map(ToString::to_string))
        .collect();
    let cfg = load_active_config(store);
    let selected_local_id = cfg
        .llm
        .default_model
        .as_ref()
        .and_then(|d| d.connection.strip_prefix("local:").map(ToString::to_string));

    let downloads: Vec<Value> = ModelDownloadManager::global()
        .list_downloads_with_store(store)
        .into_iter()
        .filter_map(|st| serde_json::to_value(st).ok())
        .map(|mut v| {
            enrich_download_status_json(store, &mut v);
            v
        })
        .collect();

    let raw_items: Vec<Value> = suite.list_records("local_model").unwrap_or_default();
    let mut disk_usage_bytes: u64 = 0;
    let items: Vec<Value> = raw_items
        .into_iter()
        .map(|mut m| {
            let id = m.str_or(&["id"], "").to_string();
            let model_name = m.str_or(&["name"], "").to_string();
            let model_repo = m.str_or(&["repository"], "").to_string();
            let model_path = m.str_or(&["path"], "").to_string();
            let is_running = running_ids.contains(&id);
            let is_selected = selected_local_id.as_deref() == Some(id.as_str());
            let matched_download = downloads.iter().find(|dl| {
                let dl_model_id = dl.str_any(&["modelId"]);
                let dl_dest = dl.str_any(&["destPath"]);
                let dl_repo = dl.str_any(&["repository"]);
                (dl_model_id.is_some_and(|mid| !mid.is_empty() && mid == id))
                    || (dl_dest.is_some_and(|dp| !dp.is_empty() && !model_path.is_empty() && dp == model_path))
                    || (dl_repo.is_some_and(|dr| {
                        !dr.is_empty()
                            && ((!model_repo.is_empty() && dr.eq_ignore_ascii_case(&model_repo))
                                || (!model_name.is_empty() && dr.eq_ignore_ascii_case(&model_name)))
                    }))
            });
            if let Some(obj) = m.as_object_mut() {
                obj.insert("running".into(), json!(is_running));
                obj.insert("selected".into(), json!(is_selected));
                obj.entry("installed".to_string())
                    .or_insert_with(|| json!(true));
                if !obj.contains_key("runtime") {
                    if let Some(eng) = obj.get("engine").and_then(|v| v.as_str()) {
                        obj.insert("runtime".into(), json!(eng));
                    }
                }
                let size_bytes = obj
                    .get("downloadBytes")
                    .or_else(|| obj.get("size_bytes"))
                    .and_then(|v| v.as_u64());
                if let Some(bytes) = size_bytes {
                    obj.entry("downloadBytes".to_string())
                        .or_insert_with(|| json!(bytes));
                    if obj.get("installed").and_then(|v| v.as_bool()) != Some(false) {
                        disk_usage_bytes = disk_usage_bytes.saturating_add(bytes);
                    }
                }
                obj.entry("deviceCompatible".to_string())
                    .or_insert_with(|| json!(true));
                obj.entry("configurationRevision".to_string())
                    .or_insert_with(|| json!(1));
                let native_ctx = obj
                    .get("nativeContextTokens")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok());
                let min_ctx = effective_min_local_context(native_ctx);
                let default_ctx = effective_default_local_context(native_ctx);
                obj.entry("minimumContextWindowTokens".to_string())
                    .or_insert_with(|| json!(min_ctx));
                let mut default_params = json!({
                    "contextTokens": default_ctx,
                    "temperature": 0.7,
                    "topP": 0.9,
                    "topK": 40,
                    "minP": 0.05,
                    "batchSize": 512,
                    "threads": 4,
                    "gpuLayers": if matches!(llama_status["backend"].as_str(), Some("cuda" | "vulkan" | "metal")) { Value::Null } else { json!(0) },
                    "flashAttention": false
                });
                if let (Some(dp), Some(existing_p)) = (
                    default_params.as_object_mut(),
                    obj.get("parameters").and_then(|v| v.as_object()),
                ) {
                    for (k, v) in existing_p {
                        dp.insert(k.clone(), v.clone());
                    }
                }
                obj.insert("parameters".into(), default_params);
                if let Some(dl) = matched_download {
                    obj.insert("download".into(), dl.clone());
                }
            }
            m
        })
        .collect();
    let mut dl_status = ModelDownloadManager::global().current_status(store);
    enrich_download_status_json(store, &mut dl_status);
    let acquisition = if dl_status.str_any(&["status"]) == Some("idle") {
        Value::Null
    } else {
        dl_status.clone()
    };
    let engine_setup = current_engine_setup_status();
    json!({
        "models": items,
        "diskUsageBytes": disk_usage_bytes,
        "minimumContextWindowTokens": MIN_LOCAL_CONTEXT_TOKENS,
        "defaultContextWindowTokens": DEFAULT_LOCAL_CONTEXT_TOKENS,
        "binaryAvailable": llama_ready,
        "engineStatus": llama_status,
        "engineSetup": engine_setup,
        "engineStatuses": {
            "llama.cpp": llama_status,
            "vllm": vllm_status
        },
        "runtimes": [
            { "id": "llama.cpp", "binaryAvailable": llama_ready, "managed": llama_status["managed"], "runtimeDir": llama_status["runtimeDir"] },
            { "id": "vllm", "binaryAvailable": vllm_ready, "managed": vllm_status["managed"], "runtimeDir": vllm_status["runtimeDir"] }
        ],
        "runningRuntimes": running,
        "hardware": hardware,
        "downloads": downloads,
        "acquisition": acquisition,
        "downloadStatus": dl_status
    })
}

/// Canonical engine-separated local model recommendations (`llama.cpp` GGUF vs `vllm` repo).
pub fn recommend_local_models_response(body: &Value) -> Value {
    let mut hw = body
        .get("hardware")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(probe_hardware);
    hw["llamaBackend"] = probe_engine_status("llama.cpp")["backend"].clone();
    let source = body.str_or(&["source"], "huggingface");
    let q_filter = body.str_or(&["query"], "").trim().to_ascii_lowercase();
    let engine_filter = body
        .str_non_empty(&["engine"])
        .map(|s| s.to_ascii_lowercase());

    let mut rec = match engine_filter.as_deref() {
        Some("vllm") => recommend_vllm_models_for_source(&hw, source),
        Some("llama.cpp") | Some("llama") | Some("llama-server") => {
            recommend_local_models_for_source(&hw, source)
        }
        _ => {
            let mut combined = recommend_local_models_for_source(&hw, source);
            let vllm_rec = recommend_vllm_models_for_source(&hw, source);
            if let (Some(cands), Some(vllm_cands)) = (
                combined.get_mut("candidates").and_then(|v| v.as_array_mut()),
                vllm_rec.get("candidates").and_then(|v| v.as_array()),
            ) {
                cands.extend(vllm_cands.iter().cloned());
            }
            combined
        }
    };

    if !q_filter.is_empty() {
        if let Some(cands) = rec.get_mut("candidates").and_then(|v| v.as_array_mut()) {
            cands.retain(|item| {
                let repo = item.str_or(&["repository"], "");
                let variant = item.str_or(&["variant"], "");
                let hay = format!("{repo} {variant}").to_ascii_lowercase();
                hay.contains(&q_filter)
            });
        }
    }
    rec
}

pub fn start_local_model_install_plan(
    store: &Store,
    suite: &ModulesSuite,
    body: &Value,
) -> Result<Value, (u16, Value)> {
    let eng = body
        .get("engine")
        .or_else(|| body.pointer("/plan/engine"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("llama.cpp")
        .to_string();
    let source = body
        .get("source")
        .or_else(|| body.pointer("/plan/source"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("huggingface")
        .to_ascii_lowercase();
    let repo = body
        .get("repository")
        .or_else(|| body.pointer("/plan/repository"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let first_file = body
        .pointer("/plan/files/0")
        .or_else(|| body.pointer("/files/0"));
    // vLLM serves HuggingFace/ModelScope repo IDs directly rather than a single GGUF file.
    if eng.eq_ignore_ascii_case("vllm") && first_file.is_none() && !repo.is_empty() {
        let model_id = format!("vllm-{}", &new_id()[..8]);
        let expected_bytes = body
            .val_any(&["expected_bytes", "expectedBytes", "totalBytes", "downloadBytes"])
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let variant = body
            .pointer("/plan/variant")
            .or_else(|| body.get("variant"))
            .and_then(|v| v.as_str())
            .unwrap_or("BF16");
        let existing_id = suite
            .list_records::<Value>("local_model")
            .unwrap_or_default()
            .into_iter()
            .find(|r| {
                r.str_any(&["engine"])
                    .is_some_and(|e| e.eq_ignore_ascii_case("vllm"))
                    && r.str_any(&["path"]) == Some(repo.as_str())
            })
            .and_then(|r| r.str_any(&["id"]).map(ToString::to_string));
        let rec_id = existing_id.unwrap_or(model_id);
        let record = json!({
            "id": rec_id,
            "name": repo,
            "displayName": repo,
            "engine": "vllm",
            "runtime": "vllm",
            "path": repo,
            "source": source,
            "quantization": variant,
            "size_bytes": expected_bytes,
            "downloadBytes": expected_bytes,
            "installed": true,
            "updated_at_ms": now_ms(),
        });
        suite
            .upsert_record("local_model", &rec_id, &record)
            .map_err(|e| (500, json!({"ok": false, "error": e.to_string()})))?;
        return Ok(json!({
            "ok": true,
            "job": {
                "id": rec_id,
                "downloadId": rec_id,
                "status": "completed",
                "engine": "vllm",
                "source": source,
                "repository": repo,
                "downloadedBytes": expected_bytes,
                "totalBytes": expected_bytes,
                "percent": 100.0
            }
        }));
    }
    let file_name = first_file
        .and_then(|f| f.str_any(&["filename", "name", "path"]))
        .or_else(|| {
            body.pointer("/plan/variant")
                .or_else(|| body.get("variant"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let url = body
        .val_any(&["url", "downloadUrl", "download_url"])
        .or_else(|| body.pointer("/plan/url"))
        .or_else(|| first_file.and_then(|f| f.get("url")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| build_local_model_download_url(&source, &repo, file_name.as_deref()));
    let Some(download_url) = url else {
        return Err((400, json!({"ok": false, "error": "missing_download_url"})));
    };
    let model_name = body
        .get("name")
        .or_else(|| body.pointer("/plan/name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| file_name.clone())
        .or_else(|| (!repo.is_empty()).then(|| repo.clone()))
        .unwrap_or_else(|| format!("model-{}", &new_id()[..8]));
    let requested_dest = body.str_any(&["dest_path", "destPath"]);
    let _ = fs::create_dir_all(managed_local_models_dir());
    let dest_path = confined_local_model_dest_path_scoped(
        requested_dest,
        Some(source.as_str()),
        (!repo.is_empty()).then_some(repo.as_str()),
        &model_name,
    )
    .display()
    .to_string();
    let sha256 = body
        .get("sha256")
        .or_else(|| first_file.and_then(|f| f.get("sha256")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let reported_bytes = body
        .val_any(&["expected_bytes", "expectedBytes", "totalBytes"])
        .or_else(|| first_file.and_then(|f| f.get("bytes")))
        .and_then(|v| v.as_u64());
    // Only enforce `expected_bytes` as a hard upper bound when the artifact is SHA-256 pinned
    // (or the caller explicitly passed `expected_bytes`). Unpinned catalog/hub estimates must
    // defer to the real HTTP Content-Length (capped at 128 GiB) so rounded estimates never abort.
    let expected_bytes = if sha256.is_some() || body.get("expected_bytes").is_some() {
        reported_bytes
    } else {
        None
    };
    let quantization = body
        .get("quantization")
        .or_else(|| body.pointer("/plan/quantization"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let plan = ModelDownloadPlan {
        id: body.str_any(&["id", "downloadId"]).map(ToString::to_string),
        name: model_name,
        engine: eng,
        url: download_url,
        dest_path,
        sha256,
        quantization,
        expected_bytes,
    };
    match ModelDownloadManager::global().start_download(store, plan) {
        Ok(dl_state) => {
            let meta_entry = json!({
                "id": dl_state.download_id,
                "repository": repo,
                "source": source,
                "totalBytes": reported_bytes.unwrap_or(0)
            });
            let mut meta_map = store
                .get_kv(KV_DOWNLOAD_META_MAP)
                .ok()
                .flatten()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            meta_map.insert(dl_state.download_id.clone(), meta_entry.clone());
            // Keep bounded map size
            while meta_map.len() > 64 {
                if let Some(first_key) = meta_map.keys().next().cloned() {
                    if first_key == dl_state.download_id {
                        break;
                    }
                    meta_map.remove(&first_key);
                } else {
                    break;
                }
            }
            let _ = store.set_kv(KV_DOWNLOAD_META_MAP, &Value::Object(meta_map));
            let _ = store.set_kv("local_model_download_meta", &meta_entry);
            let mut job = serde_json::to_value(&dl_state).unwrap_or_else(|_| json!({}));
            if let Some(obj) = job.as_object_mut() {
                obj.insert("id".into(), json!(dl_state.download_id));
                obj.insert("repository".into(), json!(repo));
                obj.insert("source".into(), json!(source));
                if obj.get("totalBytes").is_none() || obj.get("totalBytes") == Some(&Value::Null) {
                    obj.insert("totalBytes".into(), json!(reported_bytes.unwrap_or(0)));
                }
            }
            Ok(json!({"ok": true, "job": job}))
        }
        Err(e) => Err((400, json!({"ok": false, "error": e}))),
    }
}

pub fn start_local_model(
    suite: &ModulesSuite,
    id: &str,
    body: &Value,
) -> Result<Value, (u16, Value)> {
    let rec = suite.get_record::<Value>("local_model", id).ok().flatten();
    let engine = body
        .str_any(&["engine"])
        .or_else(|| rec.as_ref().and_then(|r| r.str_any(&["engine"])))
        .unwrap_or("llama.cpp");
    let model_path = body
        .str_any(&["model_path", "path"])
        .or_else(|| rec.as_ref().and_then(|r| r.str_any(&["path"])))
        .unwrap_or("");
    if body
        .bool_any(&["stopOthers", "stop_others"])
        .unwrap_or(false)
    {
        for entry in LocalModelProcessManager::global().list_running_models() {
            if let Some(other_id) = entry.str_any(&["id"]) {
                if other_id != id {
                    let _ = LocalModelProcessManager::global().stop_local_model(other_id);
                }
            }
        }
    }
    let port_num = match body.get("port") {
        None => {
            let busy_internal = LocalModelProcessManager::global()
                .list_running_models()
                .iter()
                .any(|entry| entry["port"] == 8081 && entry["id"] != id);
            let busy_external =
                !busy_internal && std::net::TcpListener::bind(("127.0.0.1", 8081)).is_err();
            if busy_internal || busy_external {
                match std::net::TcpListener::bind(("127.0.0.1", 0))
                    .and_then(|socket| socket.local_addr())
                {
                    Ok(address) => address.port(),
                    Err(error) => return Err((500, json!({"error": error.to_string()}))),
                }
            } else {
                8081
            }
        }
        Some(value) => match value
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0)
        {
            Some(port) => port,
            None => return Err((400, json!({"ok": false, "error": "invalid_port"}))),
        },
    };
    let mut extra_args: Vec<String> = body
        .arr_any(&["extra_args", "args"])
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let saved_params = body
        .get("parameters")
        .filter(|v| v.is_object())
        .or_else(|| {
            rec.as_ref()
                .and_then(|r| r.get("parameters"))
                .filter(|v| v.is_object())
        });
    if let Some(params) = saved_params {
        if engine.eq_ignore_ascii_case("llama.cpp") || engine.eq_ignore_ascii_case("llama") {
            let param_args =
                LocalModelProcessManager::llama_server_args_from_parameters(params, &extra_args);
            extra_args.extend(param_args);
        } else if engine.eq_ignore_ascii_case("vllm")
            && !extra_args
                .iter()
                .any(|a| a == "--max-model-len" || a.starts_with("--max-model-len="))
        {
            if let Some(window) = params["contextTokens"].as_u64().filter(|n| *n > 0) {
                extra_args.extend(["--max-model-len".into(), window.to_string()]);
            }
        }
    }
    if matches!(
        engine.to_ascii_lowercase().as_str(),
        "llama.cpp" | "llama-server" | "llama"
    ) {
        let native_ctx = rec
            .as_ref()
            .and_then(|r| r.u64_any(&["nativeContextTokens"]))
            .and_then(|v| u32::try_from(v).ok());
        let defaults = LocalModelProcessManager::llama_server_args_from_parameters(
            &json!({"contextTokens": effective_default_local_context(native_ctx)}),
            &extra_args,
        );
        extra_args.extend(defaults);
    }
    match LocalModelProcessManager::global().start_local_model(
        id,
        engine,
        model_path,
        port_num,
        &extra_args,
    ) {
        Ok(started) => Ok(json!({"ok": true, "runtime": started})),
        Err(e) => Err((400, json!({"ok": false, "error": e}))),
    }
}

pub fn select_local_model(
    store: &Store,
    suite: &ModulesSuite,
    id: &str,
    body: &Value,
) -> Result<Value, (u16, Value)> {
    let running = LocalModelProcessManager::global().list_running_models();
    let run_ep = running
        .iter()
        .find(|r| r.str_any(&["id"]) == Some(id))
        .and_then(|r| r.str_any(&["endpoint"]))
        .map(|ep| format!("{}/v1", ep.trim_end_matches('/')));
    let rec = suite.get_record::<Value>("local_model", id).ok().flatten();
    let preferred = rec.as_ref().and_then(|r| r["name"].as_str()).unwrap_or(id);
    let (endpoint, model_name) = if body["waitReady"] == true {
        match LocalModelProcessManager::global().wait_for_served_model(
            id,
            preferred,
            std::time::Duration::from_secs(90),
        ) {
            Ok(route) => route,
            Err(error) => return Err((503, json!({"error": error}))),
        }
    } else {
        let endpoint = body
            .str_any(&["endpoint"])
            .map(str::to_owned)
            .or(run_ep)
            .unwrap_or_else(|| "http://127.0.0.1:8081/v1".into());
        (endpoint, preferred.to_owned())
    };
    let conn_id = format!("local:{id}");
    let saved_params = rec.as_ref().and_then(|r| r.get("parameters"));
    let mut cfg = load_active_config(store);
    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
        existing.endpoint = endpoint;
        if let Some(m) = existing.models.iter_mut().find(|m| m.id == model_name) {
            apply_local_parameters_to_model_entry(m, saved_params);
        } else {
            let mut entry = ModelEntry {
                id: model_name.clone(),
                context_window: None,
                compact_threshold_tokens: None,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                reasoning_effort: None,
                capabilities: None,
            };
            apply_local_parameters_to_model_entry(&mut entry, saved_params);
            existing.models.push(entry);
        }
    } else {
        let mut entry = ModelEntry {
            id: model_name.clone(),
            context_window: None,
            compact_threshold_tokens: None,
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            reasoning_effort: None,
            capabilities: None,
        };
        apply_local_parameters_to_model_entry(&mut entry, saved_params);
        cfg.llm.connections.push(ConnectionConfig {
            id: conn_id.clone(),
            endpoint,
            protocol: Some("chat_completions".into()),
            provider: Some("local".into()),
            api_key: None,
            api_key_env: None,
            models: vec![entry],
        });
    }
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: conn_id,
        model: model_name,
    });
    if let Err(error) = save_applied_config(store, &cfg) {
        return Err((500, json!({"error": error})));
    }
    sync_web_model_profiles_cache(store);
    Ok(json!({
        "ok": true,
        "selectedId": id,
        "profiles": build_model_profiles_response(store)
    }))
}

pub fn apply_local_parameters_to_model_entry(entry: &mut ModelEntry, params: Option<&Value>) {
    let Some(p) = params.and_then(|v| v.as_object()) else {
        return;
    };
    let native_ctx = p
        .get("nativeContextTokens")
        .or_else(|| p.get("native_context_tokens"))
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok());
    let min_ctx = effective_min_local_context(native_ctx) as usize;
    if let Some(ctx) = p
        .get("contextTokens")
        .or_else(|| p.get("maxContextLength"))
        .or_else(|| p.get("context_window"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= min_ctx)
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

pub fn sync_local_model_config_to_applied_config(store: &Store, id: &str, record: &Value) {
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
        let _ = save_applied_config(store, &cfg);
        sync_web_model_profiles_cache(store);
    }
}

pub fn update_local_model_configuration(
    store: &Store,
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
    let prev_rev = existing.i64_any(&["configurationRevision"]).unwrap_or(1);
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
    sync_local_model_config_to_applied_config(store, id, &existing);
    Ok(existing)
}

pub fn remove_managed_local_model_files(path_str: &str, models_dir: &Path) {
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

pub fn delete_local_model_installation(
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
        let _ = save_applied_config(store, &cfg);
    }
    sync_web_model_profiles_cache(store);
    deleted
}
