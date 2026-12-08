// SPDX-License-Identifier: Apache-2.0
//! Core-owned provider model catalog discovery parser, `/props` enricher, and
//! default execution capability policy shared across CLI, Web, Windows, macOS,
//! iOS, and Android.

use crate::json_args::JsonValueExt;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use nola_types::ModelCapabilities;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Single authoritative default execution capabilities document exposed to all clients.
/// Multimodal `imageInput` defaults to `true` (matching `toolCalls: true`) and falls
/// back reactively if a provider rejects image inputs at runtime.
pub fn default_execution_capabilities_json() -> Value {
    let defaults = ModelCapabilities::default();
    json!({
        "toolCalls": defaults.tool_calls,
        "imageInput": defaults.image_input,
        "reasoning": defaults.reasoning,
        "samplingParameters": defaults.sampling_parameters,
        "samplingRequiresNoReasoning": false,
        "chatOutputTokenField": "auto",
    })
}

fn parse_bool(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn parse_u64(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64().filter(|&x| x > 0),
        Value::String(s) => s.trim().parse::<u64>().ok().filter(|&x| x > 0),
        _ => None,
    }
}

fn build_execution_capabilities(
    modalities: &[String],
    reasoning_supported: Option<bool>,
    reasoning_levels: &[String],
    tool_calls: Option<bool>,
    sampling_parameters: Option<bool>,
) -> Value {
    if reasoning_supported.is_none()
        && reasoning_levels.is_empty()
        && tool_calls.is_none()
        && sampling_parameters.is_none()
        && modalities.is_empty()
    {
        return Value::Null;
    }
    // Only mark `imageInput: false` when the provider explicitly declares non-empty
    // modalities omitting `"image"`; absent modality metadata remains optimistic.
    let image_input = if modalities.is_empty() {
        true
    } else {
        modalities.iter().any(|m| m.eq_ignore_ascii_case("image"))
    };
    json!({
        "toolCalls": tool_calls.unwrap_or(true),
        "imageInput": image_input,
        "reasoning": reasoning_supported.unwrap_or(!reasoning_levels.is_empty()),
        "samplingParameters": sampling_parameters.unwrap_or(false),
    })
}

/// Parse OpenAI / Anthropic / OpenRouter / llama.cpp `/models` JSON into canonical
/// Core catalog entries.
pub fn parse_provider_models_catalog(
    raw_json: &[u8],
    wire_protocol: &str,
) -> Result<Vec<Value>, String> {
    let root: Value = serde_json::from_slice(raw_json)
        .map_err(|e| format!("invalid model catalog JSON: {e}"))?;
    let models = root.arr_any(&["data", "models"])
        .ok_or_else(|| {
            "endpoint did not return a valid OpenAI/Anthropic/Gemini model list (expected JSON with 'data' or 'models' array)".to_string()
        })?;
    let mut out = Vec::with_capacity(models.len());
    for entry in models {
        let Some(raw_id) = entry.str_non_empty(&["id", "slug", "name"])
        else {
            continue;
        };
        let id = raw_id.strip_prefix("models/").unwrap_or(raw_id);
        let display_name = entry.str_non_empty(&["display_name", "displayName", "title", "name"])
            .map(|s| s.strip_prefix("models/").unwrap_or(s))
            .unwrap_or(id);

        let mut reasoning_levels: Vec<String> = Vec::new();
        if let Some(arr) = entry.arr_any(&["supported_reasoning_levels", "reasoning_levels"])
        {
            for item in arr {
                let eff = item
                    .as_str()
                    .or_else(|| item.str_any(&["effort"]))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(e) = eff {
                    if !reasoning_levels.iter().any(|x| x == e) {
                        reasoning_levels.push(e.to_string());
                    }
                }
            }
        }

        let limits = entry.get("limit").and_then(|v| v.as_object());
        let top_provider = entry.get("top_provider").and_then(|v| v.as_object());
        let architecture = entry.get("architecture").and_then(|v| v.as_object());
        let meta = entry.get("meta").and_then(|v| v.as_object());

        let context_window = parse_u64(entry.get("context_window"))
            .or_else(|| parse_u64(entry.get("context_length")))
            .or_else(|| parse_u64(entry.get("max_model_len")))
            .or_else(|| parse_u64(entry.get("inputTokenLimit")))
            .or_else(|| parse_u64(limits.and_then(|m| m.get("context"))))
            .or_else(|| parse_u64(top_provider.and_then(|m| m.get("context_length"))))
            .or_else(|| parse_u64(meta.and_then(|m| m.get("n_ctx_train"))));

        let output_limit = parse_u64(entry.get("output_limit"))
            .or_else(|| parse_u64(entry.get("max_output_tokens")))
            .or_else(|| parse_u64(entry.get("max_completion_tokens")))
            .or_else(|| parse_u64(entry.get("outputTokenLimit")))
            .or_else(|| parse_u64(limits.and_then(|m| m.get("output"))))
            .or_else(|| parse_u64(top_provider.and_then(|m| m.get("max_completion_tokens"))));

        let modalities: Vec<String> = entry
            .pointer("/modalities/input")
            .or_else(|| entry.get("modalities"))
            .or_else(|| architecture.and_then(|a| a.get("input_modalities")))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let supported_params: Vec<&str> = entry.arr_any(&["supported_parameters"])
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();

        let tool_calls = parse_bool(entry.get("tool_call")).or_else(|| {
            if supported_params.is_empty() {
                None
            } else {
                Some(supported_params.contains(&"tools"))
            }
        });
        let supports_reasoning_param = supported_params.contains(&"reasoning")
            || supported_params.contains(&"include_reasoning")
            || supported_params.contains(&"reasoning_effort");
        let reasoning_supported = parse_bool(entry.get("reasoning"))
            .or_else(|| parse_bool(entry.get("thinking")))
            .or_else(|| parse_bool(entry.pointer("/capabilities/thinking/supported")))
            .or_else(|| parse_bool(entry.pointer("/capabilities/thinking")))
            .or_else(|| parse_bool(entry.pointer("/capabilities/reasoning/supported")))
            .or_else(|| parse_bool(entry.pointer("/capabilities/reasoning")))
            .or_else(|| parse_bool(entry.pointer("/reasoning/supported")))
            .or(if supports_reasoning_param {
                Some(true)
            } else {
                None
            });
        if reasoning_levels.is_empty() && (supports_reasoning_param || reasoning_supported == Some(true)) {
            reasoning_levels = vec![
                "none".into(),
                "low".into(),
                "medium".into(),
                "high".into(),
            ];
        }
        let sampling_parameters = parse_bool(entry.get("temperature")).or_else(|| {
            if supported_params.is_empty() {
                None
            } else {
                Some(supported_params.contains(&"temperature"))
            }
        });
        let summary_supported = parse_bool(entry.get("summary_supported"));

        let exec_caps = build_execution_capabilities(
            &modalities,
            reasoning_supported,
            &reasoning_levels,
            tool_calls,
            sampling_parameters,
        );

        out.push(json!({
            "model_id": id,
            "display_name": display_name,
            "protocol": wire_protocol,
            "context_window": context_window,
            "output_limit": output_limit,
            "modalities": modalities,
            "reasoning_levels": reasoning_levels,
            "summary_supported": summary_supported,
            "execution_capabilities": exec_caps,
        }));
    }
    Ok(out)
}

/// Enrich parsed catalog entries with llama.cpp / Strata `/props` metadata.
pub fn enrich_catalog_with_props(models: &mut [Value], props_json: &[u8]) {
    let Ok(root) = serde_json::from_slice::<Value>(props_json) else {
        return;
    };
    let Some(obj) = root.as_object() else {
        return;
    };
    let template_caps = obj.get("chat_template_caps").and_then(|v| v.as_object());
    let modalities_obj = obj.get("modalities").and_then(|v| v.as_object());
    let gen_settings = obj
        .get("default_generation_settings")
        .and_then(|v| v.as_object());
    let gen_params = gen_settings
        .and_then(|g| g.get("params"))
        .and_then(|v| v.as_object());
    let chat_template = obj.str_or(&["chat_template"], "");
    let model_alias = obj.str_non_empty(&["model_alias"]);

    let supports_reasoning =
        parse_bool(template_caps.and_then(|c| c.get("supports_preserve_reasoning"))).or_else(
            || {
                if chat_template.contains("enable_thinking") || chat_template.contains("<think>") {
                    Some(true)
                } else {
                    None
                }
            },
        );
    let supports_tools = parse_bool(template_caps.and_then(|c| c.get("supports_tool_calls")))
        .or_else(|| parse_bool(template_caps.and_then(|c| c.get("supports_tools"))));
    let supports_vision = parse_bool(modalities_obj.and_then(|m| m.get("vision")));
    let supports_audio = parse_bool(modalities_obj.and_then(|m| m.get("audio"))) == Some(true);
    let props_context = parse_u64(gen_settings.and_then(|g| g.get("n_ctx")));
    let props_output = parse_u64(gen_params.and_then(|p| p.get("n_predict")));

    let model_count = models.len();
    for entry in models.iter_mut() {
        let Some(m) = entry.as_object_mut() else {
            continue;
        };
        let mid = m.str_or(&["model_id"], "");
        let matches_target = model_count == 1
            || model_alias.is_some_and(|alias| mid.eq_ignore_ascii_case(alias));
        if !matches_target {
            continue;
        }
        if m.get("context_window").is_none_or(Value::is_null) {
            if let Some(ctx) = props_context {
                m.insert("context_window".into(), json!(ctx));
            }
        }
        if m.get("output_limit").is_none_or(Value::is_null) {
            if let Some(out_lim) = props_output {
                m.insert("output_limit".into(), json!(out_lim));
            }
        }
        let mut modalities: Vec<String> = m.arr_any(&["modalities"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(vision) = supports_vision {
            if modalities.is_empty() {
                modalities.push("text".into());
            }
            if vision && !modalities.iter().any(|x| x == "image") {
                modalities.push("image".into());
            }
        }
        if supports_audio {
            if modalities.is_empty() {
                modalities.push("text".into());
            }
            if !modalities.iter().any(|x| x == "audio") {
                modalities.push("audio".into());
            }
        }
        m.insert("modalities".into(), json!(modalities));

        let mut levels: Vec<String> = m.arr_any(&["reasoning_levels"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if supports_reasoning == Some(true) && levels.is_empty() {
            levels = vec![
                "none".into(),
                "low".into(),
                "medium".into(),
                "high".into(),
            ];
            m.insert("reasoning_levels".into(), json!(levels));
        }

        let existing_caps = m.get("execution_capabilities").and_then(|v| v.as_object());
        let existing_tools = existing_caps.and_then(|c| c.get("toolCalls")).and_then(|v| v.as_bool());
        let existing_reasoning = existing_caps.and_then(|c| c.get("reasoning")).and_then(|v| v.as_bool());
        let existing_sampling = existing_caps
            .and_then(|c| c.get("samplingParameters"))
            .and_then(|v| v.as_bool());

        let new_caps = build_execution_capabilities(
            &modalities,
            existing_reasoning.or(supports_reasoning),
            &levels,
            existing_tools.or(supports_tools),
            existing_sampling,
        );
        if !new_caps.is_null() {
            m.insert("execution_capabilities".into(), new_caps);
        }
    }
}

/// Core-owned remote model endpoint URL admission & classification shared across
/// Android, iOS, macOS, Web, Windows, and CLI.
pub fn validate_remote_endpoint_url(raw: &str) -> Value {
    let trimmed = raw.trim();
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return json!({"valid": false, "normalized": Value::Null, "is_loopback": false, "is_lan": false});
    };
    let scheme = parsed.scheme();
    let valid = matches!(scheme, "http" | "https")
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none();
    if !valid {
        return json!({"valid": false, "normalized": Value::Null, "is_loopback": false, "is_lan": false});
    }
    let normalized = trimmed.trim_end_matches('/').to_string();
    let is_loopback = nola_llm::is_loopback_url(&normalized);
    let is_lan = nola_llm::is_local_or_lan_endpoint(&normalized);
    json!({
        "valid": true,
        "normalized": normalized,
        "is_loopback": is_loopback,
        "is_lan": is_lan,
    })
}

/// Core-owned HTTP `/models` + `/props` discovery with bounded size/timeout and
/// no-redirect policy, returning canonical catalog entries.
pub fn discover_provider_models_catalog(
    endpoint: &str,
    wire_protocol: &str,
    api_key: &str,
) -> Result<Vec<Value>, String> {
    let validated = validate_remote_endpoint_url(endpoint);
    if validated["valid"] != true {
        return Err("invalid remote endpoint URL".into());
    }
    let base = validated["normalized"].as_str().unwrap_or(endpoint).trim_end_matches('/');
    let models_url = if wire_protocol == "anthropic" && !base.ends_with("/v1") {
        format!("{base}/v1/models")
    } else {
        format!("{base}/models")
    };
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("failed to build discovery HTTP client: {e}"))?;

    let mut req = client.get(&models_url);
    if wire_protocol == "anthropic" {
        req = req.header("anthropic-version", "2023-06-01");
        if !api_key.is_empty() {
            req = req.header("x-api-key", api_key);
        }
    } else if !api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {api_key}"));
    }

    let resp = req
        .send()
        .map_err(|e| format!("model catalog request failed: {e}"))?;
    let status = resp.status();
    let body = resp
        .bytes()
        .map_err(|e| format!("failed to read catalog response: {e}"))?;
    if body.len() > 8 * 1024 * 1024 {
        return Err(format!("model catalog response exceeded 8 MiB ({} bytes)", body.len()));
    }
    if !status.is_success() {
        let msg = nola_llm::extract_provider_error_message(&String::from_utf8_lossy(&body));
        return Err(format!("HTTP {}: {}", status.as_u16(), msg));
    }

    let mut models = parse_provider_models_catalog(&body, wire_protocol)?;
    if wire_protocol != "anthropic" && !models.is_empty() {
        let root_base = base.strip_suffix("/v1").unwrap_or(base);
        let props_url = format!("{root_base}/props");
        let props_client = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(3))
            .timeout(std::time::Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .build();
        if let Ok(pc) = props_client {
            let mut preq = pc.get(&props_url);
            if !api_key.is_empty() {
                preq = preq.header("Authorization", format!("Bearer {api_key}"));
            }
            if let Ok(presp) = preq.send() {
                if presp.status().is_success() {
                    if let Ok(pbytes) = presp.bytes() {
                        if pbytes.len() <= 2 * 1024 * 1024 {
                            enrich_catalog_with_props(&mut models, &pbytes);
                        }
                    }
                }
            }
        }
    }
    enrich_catalog_with_known_metadata(&mut models, endpoint, true);
    Ok(models)
}

const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";
const METADATA_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
const METADATA_NEGATIVE_COOLDOWN_MS: i64 = 5 * 60 * 1_000;

/// Compact canonical metadata for a known model (sourced from `models.dev` and/or local Codex cache).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownModelMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_levels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modalities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling_parameters: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedMetadataRegistry {
    fetched_at_ms: i64,
    models: BTreeMap<String, KnownModelMetadata>,
}

#[derive(Debug, Default)]
struct RuntimeMetadataCache {
    fetched_at_ms: i64,
    last_failed_fetch_ms: i64,
    loaded_disk: bool,
    models: BTreeMap<String, KnownModelMetadata>,
}

static MODEL_METADATA_CACHE: OnceLock<RwLock<RuntimeMetadataCache>> = OnceLock::new();

fn metadata_cache() -> &'static RwLock<RuntimeMetadataCache> {
    MODEL_METADATA_CACHE.get_or_init(|| RwLock::new(RuntimeMetadataCache::default()))
}

fn provider_priority_rank(provider: &str) -> u8 {
    match provider {
        "openai" | "anthropic" | "google" | "deepseek" | "xai" | "mistral" | "cohere"
        | "alibaba" | "moonshotai" | "zhipuai" | "qwen" => 0,
        "openrouter" | "togetherai" | "fireworks-ai" | "groq" | "azure" | "amazon-bedrock"
        | "google-vertex" => 1,
        _ => 2,
    }
}

/// Infer canonical `models.dev` provider key from an API endpoint URL.
pub fn infer_provider_from_endpoint(endpoint: &str) -> Option<&'static str> {
    let parsed = reqwest::Url::parse(endpoint.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "api.openai.com" || host.ends_with(".openai.com") || host == "chatgpt.com" {
        Some("openai")
    } else if host == "api.anthropic.com" || host.ends_with(".anthropic.com") {
        Some("anthropic")
    } else if host == "generativelanguage.googleapis.com" || host.ends_with(".googleapis.com") {
        Some("google")
    } else if host == "api.deepseek.com" || host.ends_with(".deepseek.com") {
        Some("deepseek")
    } else if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        Some("openrouter")
    } else if host == "api.x.ai" || host.ends_with(".x.ai") {
        Some("xai")
    } else if host == "api.mistral.ai" || host.ends_with(".mistral.ai") {
        Some("mistral")
    } else if host == "api.moonshot.cn" || host == "api.moonshot.ai" {
        Some("moonshotai")
    } else if host.contains("dashscope.aliyuncs.com") {
        Some("alibaba")
    } else if host == "open.bigmodel.cn" || host == "api.z.ai" {
        Some("zhipuai")
    } else {
        None
    }
}

/// Parse `https://models.dev/api.json` into a compact lookup table keyed by
/// `"<provider>/<model_id>"` and canonical unqualified `"<model_id>"`.
pub fn parse_models_dev_registry(
    raw_json: &[u8],
) -> Result<BTreeMap<String, KnownModelMetadata>, String> {
    let root: Value = serde_json::from_slice(raw_json)
        .map_err(|e| format!("invalid models.dev JSON: {e}"))?;
    let Some(providers) = root.as_object() else {
        return Err("models.dev payload is not a JSON object".into());
    };
    let mut out: BTreeMap<String, KnownModelMetadata> = BTreeMap::new();
    let mut unqualified_rank: BTreeMap<String, u8> = BTreeMap::new();

    for (provider_key, provider_val) in providers {
        let Some(models_obj) = provider_val.get("models").and_then(|v| v.as_object()) else {
            continue;
        };
        let prov_lower = provider_key.trim().to_ascii_lowercase();
        let rank = provider_priority_rank(&prov_lower);
        for (model_key, entry) in models_obj {
            let model_id = entry.str_any(&["id"])
                .unwrap_or(model_key.as_str())
                .trim();
            if model_id.is_empty() {
                continue;
            }
            let limits = entry.get("limit").and_then(|v| v.as_object());
            let context_window = parse_u64(limits.and_then(|l| l.get("context")))
                .or_else(|| parse_u64(limits.and_then(|l| l.get("input"))))
                .map(|v| v as usize)
                .filter(|&v| v >= 512);
            let output_limit = parse_u64(limits.and_then(|l| l.get("output")))
                .map(|v| v as usize)
                .filter(|&v| v > 0);
            if context_window.is_none() && output_limit.is_none() {
                continue;
            }
            let modalities: Vec<String> = entry
                .pointer("/modalities/input")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                        .map(|s| s.to_ascii_lowercase())
                        .collect()
                })
                .unwrap_or_default();
            let meta = KnownModelMetadata {
                context_window,
                output_limit,
                reasoning: parse_bool(entry.get("reasoning")),
                reasoning_levels: Vec::new(),
                modalities,
                tool_calls: parse_bool(entry.get("tool_call")),
                sampling_parameters: parse_bool(entry.get("temperature")),
            };

            let id_lower = model_id.to_ascii_lowercase();
            let scoped_key = format!("{prov_lower}/{id_lower}");
            out.insert(scoped_key, meta.clone());

            let bare_id = id_lower
                .rsplit_once('/')
                .map(|(_, b)| b.to_string())
                .unwrap_or_else(|| id_lower.clone());
            let prev_rank = unqualified_rank.get(&bare_id).copied().unwrap_or(u8::MAX);
            if rank < prev_rank || (rank == prev_rank && !out.contains_key(&bare_id)) {
                unqualified_rank.insert(bare_id.clone(), rank);
                out.insert(bare_id, meta);
            }
        }
    }
    Ok(out)
}

/// Parse Codex / ChatGPT SIWC `models_cache.json` into canonical metadata entries.
pub fn parse_codex_models_cache(
    raw_json: &[u8],
) -> Result<BTreeMap<String, KnownModelMetadata>, String> {
    let root: Value = serde_json::from_slice(raw_json)
        .map_err(|e| format!("invalid codex models_cache JSON: {e}"))?;
    let Some(models) = root.arr_any(&["models"]) else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for entry in models {
        let Some(slug) = entry.str_non_empty(&["slug"])
        else {
            continue;
        };
        let context_window = parse_u64(entry.get("context_window"))
            .or_else(|| parse_u64(entry.get("max_context_window")))
            .map(|v| v as usize)
            .filter(|&v| v >= 512);
        let output_limit = parse_u64(entry.get("max_output_tokens"))
            .map(|v| v as usize)
            .filter(|&v| v > 0);
        let reasoning_levels: Vec<String> = entry.arr_any(&["supported_reasoning_levels"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.as_str()
                            .or_else(|| item.str_any(&["effort"]))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let modalities: Vec<String> = entry.arr_any(&["input_modalities"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let meta = KnownModelMetadata {
            context_window,
            output_limit,
            reasoning: (!reasoning_levels.is_empty()).then_some(true),
            reasoning_levels,
            modalities,
            tool_calls: Some(true),
            sampling_parameters: None,
        };
        let lower = slug.to_ascii_lowercase();
        out.insert(format!("openai/{lower}"), meta.clone());
        out.insert(lower, meta);
    }
    Ok(out)
}

fn registry_cache_path() -> PathBuf {
    crate::config::default_home_dir()
        .join("cache")
        .join("model_metadata_registry.json")
}

fn codex_models_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|p| PathBuf::from(p).join(".codex"))
        })?;
    let path = base.join("models_cache.json");
    path.is_file().then_some(path)
}

fn merge_metadata(existing: &mut KnownModelMetadata, overlay: KnownModelMetadata) {
    if existing.context_window.is_none() && overlay.context_window.is_some() {
        existing.context_window = overlay.context_window;
    }
    if existing.output_limit.is_none() && overlay.output_limit.is_some() {
        existing.output_limit = overlay.output_limit;
    }
    if overlay.reasoning.is_some() {
        existing.reasoning = overlay.reasoning;
    }
    if !overlay.reasoning_levels.is_empty() {
        existing.reasoning_levels = overlay.reasoning_levels;
    }
    if !overlay.modalities.is_empty() {
        existing.modalities = overlay.modalities;
    }
    if existing.tool_calls.is_none() && overlay.tool_calls.is_some() {
        existing.tool_calls = overlay.tool_calls;
    }
    if existing.sampling_parameters.is_none() && overlay.sampling_parameters.is_some() {
        existing.sampling_parameters = overlay.sampling_parameters;
    }
}

fn metadata_network_allowed() -> bool {
    if cfg!(test) {
        return false;
    }
    let offline = std::env::var("NOLA_OFFLINE")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false);
    let disabled = std::env::var("NOLA_DISABLE_MODELS_DEV")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false);
    !offline && !disabled
}

fn fetch_models_dev_registry_live(timeout_secs: u64) -> Option<BTreeMap<String, KnownModelMetadata>> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(timeout_secs.min(3)))
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .user_agent("Nola/2.0")
        .build()
        .ok()?;
    let resp = client.get(MODELS_DEV_API_URL).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().ok()?;
    if bytes.len() > 24 * 1024 * 1024 {
        return None;
    }
    parse_models_dev_registry(&bytes).ok()
}

fn overlay_codex_cache(models: &mut BTreeMap<String, KnownModelMetadata>) {
    let Some(path) = codex_models_cache_path() else {
        return;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    if bytes.len() > 16 * 1024 * 1024 {
        return;
    }
    if let Ok(codex_entries) = parse_codex_models_cache(&bytes) {
        for (k, v) in codex_entries {
            models
                .entry(k)
                .and_modify(|existing| merge_metadata(existing, v.clone()))
                .or_insert(v);
        }
    }
}

fn ensure_metadata_cache_loaded(allow_network_refresh: bool, timeout_secs: u64) {
    let now = nola_types::now_ms();
    let needs_refresh = {
        let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
        if !guard.loaded_disk {
            guard.loaded_disk = true;
            let cache_path = registry_cache_path();
            if let Ok(bytes) = std::fs::read(&cache_path) {
                if let Ok(persisted) = serde_json::from_slice::<PersistedMetadataRegistry>(&bytes) {
                    guard.fetched_at_ms = persisted.fetched_at_ms;
                    for (k, v) in persisted.models {
                        guard
                            .models
                            .entry(k)
                            .and_modify(|existing| merge_metadata(existing, v.clone()))
                            .or_insert(v);
                    }
                }
            }
            overlay_codex_cache(&mut guard.models);
        }
        let stale = guard.fetched_at_ms <= 0
            || now.saturating_sub(guard.fetched_at_ms) >= METADATA_CACHE_TTL_MS;
        let in_cooldown = guard.last_failed_fetch_ms > 0
            && now.saturating_sub(guard.last_failed_fetch_ms) < METADATA_NEGATIVE_COOLDOWN_MS;
        allow_network_refresh && metadata_network_allowed() && stale && !in_cooldown
    };

    if !needs_refresh {
        return;
    }

    static REFRESH_IN_FLIGHT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if REFRESH_IN_FLIGHT
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return;
    }

    // Refresh asynchronously on a detached background thread so synchronous
    // projection/startup reads (including iOS main-thread FFI calls) never
    // block on reqwest::blocking::Client or trigger QoS priority inversions.
    let _ = std::thread::Builder::new()
        .name("nola-model-catalog-refresh".into())
        .spawn(move || {
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    REFRESH_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
                }
            }
            let _guard = Guard;
            if let Some(mut fetched) = fetch_models_dev_registry_live(timeout_secs) {
                let persisted = PersistedMetadataRegistry {
                    fetched_at_ms: now,
                    models: fetched.clone(),
                };
                let cache_path = registry_cache_path();
                if let Some(parent) = cache_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(serialized) = serde_json::to_vec(&persisted) {
                    let tmp = cache_path.with_extension("json.tmp");
                    if std::fs::write(&tmp, &serialized).is_ok() {
                        let _ = std::fs::rename(&tmp, &cache_path);
                    }
                }
                overlay_codex_cache(&mut fetched);
                let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
                guard.fetched_at_ms = now;
                for (k, v) in fetched {
                    guard
                        .models
                        .entry(k)
                        .and_modify(|existing| merge_metadata(existing, v.clone()))
                        .or_insert(v);
                }
            } else {
                let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
                guard.last_failed_fetch_ms = now;
            }
        });
}

/// Look up known model metadata from a parsed registry table by optional endpoint provider & model ID.
pub fn lookup_metadata_in_map(
    map: &BTreeMap<String, KnownModelMetadata>,
    endpoint: &str,
    model_id: &str,
) -> Option<KnownModelMetadata> {
    let normalized = model_id.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let bare = normalized
        .rsplit_once('/')
        .map(|(_, b)| b)
        .unwrap_or(normalized.as_str());
    if let Some(provider) = infer_provider_from_endpoint(endpoint) {
        if let Some(m) = map.get(&format!("{provider}/{normalized}")) {
            return Some(m.clone());
        }
        if bare != normalized {
            if let Some(m) = map.get(&format!("{provider}/{bare}")) {
                return Some(m.clone());
            }
        }
    }
    map.get(&normalized)
        .or_else(|| map.get(bare))
        .cloned()
}

/// Look up known metadata for `(endpoint, model_id)` using the Core compact `models.dev` cache
/// plus local Codex `models_cache.json`.
pub fn lookup_known_model_metadata(
    endpoint: &str,
    model_id: &str,
    allow_network_refresh: bool,
) -> Option<KnownModelMetadata> {
    ensure_metadata_cache_loaded(allow_network_refresh, 3);
    let guard = metadata_cache().read().unwrap_or_else(|e| e.into_inner());
    lookup_metadata_in_map(&guard.models, endpoint, model_id)
}

/// Authoritative Core context-window resolution chain:
/// 1. Explicit model config (`configured >= 512`)
/// 2. Known model metadata (`models.dev` compact cache + local Codex `models_cache.json`)
/// 3. Default 256K (`nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS`)
pub fn resolve_model_context_window(
    configured: Option<usize>,
    endpoint: &str,
    model_id: &str,
    allow_network_refresh: bool,
) -> usize {
    if let Some(w) = configured.filter(|&v| v >= 512) {
        return nola_types::resolve_context_window(Some(w));
    }
    if !model_id.trim().is_empty() {
        let is_local = !endpoint.trim().is_empty() && nola_llm::is_loopback_url(endpoint);
        if let Some(meta) =
            lookup_known_model_metadata(endpoint, model_id, allow_network_refresh && !is_local)
        {
            if let Some(w) = meta.context_window.filter(|&v| v >= 512) {
                return nola_types::resolve_context_window(Some(w));
            }
        }
    }
    nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS
}

/// Resolve whether sampling parameters (`temperature`, `top_p`, `top_k`) should be enabled
/// on a route:
/// 1. Explicit capability override (`explicit_caps`) wins.
/// 2. Known metadata from `models.dev` (`sampling_parameters: Some(true | false)`) applies next.
/// 3. For unknown custom models with no metadata, enable only when the user explicitly
///    configured a sampling parameter (protected by runtime 400 strip-and-retry).
pub fn resolve_sampling_parameters_capability(
    explicit_caps: Option<&nola_types::ModelCapabilities>,
    endpoint: &str,
    model_id: &str,
    has_explicit_sampling_value: bool,
    allow_network_refresh: bool,
) -> bool {
    if let Some(caps) = explicit_caps {
        return caps.sampling_parameters;
    }
    if !model_id.trim().is_empty() {
        let is_local = !endpoint.trim().is_empty() && nola_llm::is_loopback_url(endpoint);
        if let Some(meta) =
            lookup_known_model_metadata(endpoint, model_id, allow_network_refresh && !is_local)
        {
            if let Some(sp) = meta.sampling_parameters {
                return sp;
            }
        }
    }
    has_explicit_sampling_value
}

/// Resolve whether reasoning (and its supported effort levels) should be enabled on a route:
/// 1. Explicit capability override (`explicit_caps`) wins.
/// 2. Provider/registry metadata (`models.dev` compact cache + local Codex `models_cache.json`)
///    applies next (`reasoning: Some(true | false)` or non-empty `reasoning_levels`).
/// 3. Name-based fallback heuristic (`fallback_reasoning`, `fallback_levels`) is used only when
///    neither explicit config nor provider/registry metadata specifies reasoning support.
pub fn resolve_reasoning_capability(
    explicit_caps: Option<&nola_types::ModelCapabilities>,
    endpoint: &str,
    model_id: &str,
    fallback_reasoning: bool,
    fallback_levels: &[String],
    allow_network_refresh: bool,
) -> (bool, Vec<String>) {
    if let Some(caps) = explicit_caps {
        return (caps.reasoning, caps.supported_reasoning_levels.clone());
    }
    if !model_id.trim().is_empty() {
        let is_local = !endpoint.trim().is_empty() && nola_llm::is_loopback_url(endpoint);
        if let Some(meta) =
            lookup_known_model_metadata(endpoint, model_id, allow_network_refresh && !is_local)
        {
            if let Some(reasoning) = meta.reasoning {
                let levels = if !reasoning {
                    Vec::new()
                } else if !meta.reasoning_levels.is_empty() {
                    meta.reasoning_levels
                } else if !fallback_levels.is_empty() {
                    fallback_levels.to_vec()
                } else {
                    vec!["low".into(), "medium".into(), "high".into()]
                };
                return (reasoning, levels);
            }
            if !meta.reasoning_levels.is_empty() {
                return (true, meta.reasoning_levels);
            }
        }
    }
    (fallback_reasoning, fallback_levels.to_vec())
}

/// Resolve max output tokens from explicit config or provider/registry metadata (`output_limit`).
pub fn resolve_model_output_limit(
    configured: Option<usize>,
    endpoint: &str,
    model_id: &str,
    allow_network_refresh: bool,
) -> Option<usize> {
    if let Some(limit) = configured.filter(|&v| v > 0) {
        return Some(limit);
    }
    if !model_id.trim().is_empty() {
        let is_local = !endpoint.trim().is_empty() && nola_llm::is_loopback_url(endpoint);
        if let Some(meta) =
            lookup_known_model_metadata(endpoint, model_id, allow_network_refresh && !is_local)
        {
            if let Some(limit) = meta.output_limit.filter(|&v| v > 0) {
                return Some(limit);
            }
        }
    }
    None
}

/// Ingest a live provider `/models` JSON response into the in-memory metadata cache so
/// subsequent `resolve_reasoning_capability`, `resolve_model_context_window`,
/// `resolve_model_output_limit`, and `resolve_sampling_parameters_capability` calls
/// honor provider-declared capabilities for newly discovered or custom models.
pub fn ingest_provider_models_json(endpoint: &str, wire_protocol: &str, raw_json: &[u8]) {
    let Ok(entries) = parse_provider_models_catalog(raw_json, wire_protocol) else {
        return;
    };
    if entries.is_empty() {
        return;
    }
    let provider_prefix = infer_provider_from_endpoint(endpoint);
    let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
    for entry in entries {
        let Some(model_id) = entry.str_non_empty(&["model_id", "id"]) else {
            continue;
        };
        let exec_caps = entry.get("execution_capabilities");
        let reasoning_levels: Vec<String> = entry
            .arr_any(&["reasoning_levels"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let reasoning = exec_caps
            .and_then(|c| parse_bool(c.get("reasoning")))
            .or_else(|| {
                if !reasoning_levels.is_empty() {
                    Some(true)
                } else {
                    None
                }
            });
        let modalities: Vec<String> = entry
            .arr_any(&["modalities"])
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let meta = KnownModelMetadata {
            context_window: parse_u64(entry.get("context_window"))
                .map(|v| v as usize)
                .filter(|&v| v >= 512),
            output_limit: parse_u64(entry.get("output_limit"))
                .map(|v| v as usize)
                .filter(|&v| v > 0),
            reasoning,
            reasoning_levels,
            modalities,
            tool_calls: exec_caps.and_then(|c| parse_bool(c.get("toolCalls"))),
            sampling_parameters: exec_caps.and_then(|c| parse_bool(c.get("samplingParameters"))),
        };
        let id_lower = model_id.to_ascii_lowercase();
        let bare = id_lower
            .rsplit_once('/')
            .map(|(_, b)| b.to_string())
            .unwrap_or_else(|| id_lower.clone());
        if let Some(prov) = provider_prefix {
            let scoped = format!("{prov}/{id_lower}");
            guard
                .models
                .entry(scoped)
                .and_modify(|existing| merge_metadata(existing, meta.clone()))
                .or_insert_with(|| meta.clone());
        }
        guard
            .models
            .entry(id_lower.clone())
            .and_modify(|existing| merge_metadata(existing, meta.clone()))
            .or_insert_with(|| meta.clone());
        if bare != id_lower {
            guard
                .models
                .entry(bare)
                .and_modify(|existing| merge_metadata(existing, meta.clone()))
                .or_insert(meta);
        }
    }
}

/// Fill ONLY missing metadata fields on discovered catalog entries from a supplied lookup map.
pub fn enrich_catalog_entries_from_map(
    models: &mut [Value],
    endpoint: &str,
    map: &BTreeMap<String, KnownModelMetadata>,
) {
    for entry in models.iter_mut() {
        let Some(obj) = entry.as_object_mut() else {
            continue;
        };
        let Some(model_id) = obj.str_any(&["model_id", "id"])
            .map(ToString::to_string)
        else {
            continue;
        };
        let Some(meta) = lookup_metadata_in_map(map, endpoint, &model_id) else {
            continue;
        };
        if obj.get("context_window").is_none_or(|v| v.is_null()) {
            if let Some(cw) = meta.context_window {
                obj.insert("context_window".into(), json!(cw));
            }
        }
        if obj.get("output_limit").is_none_or(|v| v.is_null()) {
            if let Some(ol) = meta.output_limit {
                obj.insert("output_limit".into(), json!(ol));
            }
        }
        let modalities_empty = obj.arr_any(&["modalities"])
            .is_none_or(|a| a.is_empty());
        if modalities_empty && !meta.modalities.is_empty() {
            obj.insert("modalities".into(), json!(meta.modalities));
        }
        let levels_empty = obj.arr_any(&["reasoning_levels"])
            .is_none_or(|a| a.is_empty());
        if levels_empty && !meta.reasoning_levels.is_empty() {
            obj.insert("reasoning_levels".into(), json!(meta.reasoning_levels));
        }
        if obj.get("execution_capabilities").is_none_or(|v| v.is_null()) {
            let caps = build_execution_capabilities(
                &meta.modalities,
                meta.reasoning,
                &meta.reasoning_levels,
                meta.tool_calls,
                meta.sampling_parameters,
            );
            if !caps.is_null() {
                obj.insert("execution_capabilities".into(), caps);
            }
        }
    }
}

/// Enrich discovered provider catalog entries with missing `context_window`, `output_limit`,
/// `modalities`, and `reasoning_levels` from Core's `models.dev` + local Codex metadata cache.
pub fn enrich_catalog_with_known_metadata(
    models: &mut [Value],
    endpoint: &str,
    allow_network_refresh: bool,
) {
    ensure_metadata_cache_loaded(allow_network_refresh, 6);
    let guard = metadata_cache().read().unwrap_or_else(|e| e.into_inner());
    enrich_catalog_entries_from_map(models, endpoint, &guard.models);
}

/// Core-owned canonical error classification (HTTP status + provider body -> structured
/// code, category, retryable, recovery_action, image-unsupported & context-overflow flags).
pub fn classify_provider_error_json(
    status_code: Option<u16>,
    raw_body: &str,
    code_hint: Option<&str>,
) -> Value {
    classify_provider_error_with_context_json(status_code, raw_body, code_hint, None)
}

/// Same as `classify_provider_error_json`, additionally computing `recommended_context_window`
/// (dynamically halved via Core policy) when `is_context_overflow` is true.
pub fn classify_provider_error_with_context_json(
    status_code: Option<u16>,
    raw_body: &str,
    code_hint: Option<&str>,
    current_context_window: Option<usize>,
) -> Value {
    let extracted = nola_llm::extract_provider_error_message(raw_body);
    let llm_err = match status_code {
        Some(status) => nola_llm::LlmError::Status {
            status,
            body: raw_body.to_string(),
        },
        None => nola_llm::LlmError::Wire(raw_body.to_string()),
    };
    let is_image_unsupported = nola_llm::is_image_input_unsupported_error(&llm_err);
    let is_context_overflow = matches!(status_code, Some(400 | 413) | None)
        && nola_types::is_context_overflow_message(raw_body);
    let recommended_context_window = is_context_overflow.then(|| {
        let base = nola_types::resolve_context_window(current_context_window);
        nola_types::next_context_window_on_overflow(base, Some(raw_body))
    });

    let code = if let Some(c) = code_hint.filter(|s| !s.trim().is_empty()) {
        c.trim().to_string()
    } else if is_context_overflow {
        "context_length_exceeded".into()
    } else if is_image_unsupported {
        "image_input_unsupported".into()
    } else {
        match status_code {
            Some(401) => "unauthorized".into(),
            Some(403) => "forbidden".into(),
            Some(404) => "not_found".into(),
            Some(408) => "model_timeout".into(),
            Some(429) => "rate_limited".into(),
            Some(500..=599) => "provider_unavailable".into(),
            Some(400..=499) => "invalid_request".into(),
            _ => "network_error".into(),
        }
    };
    let canonical = nola_types::CanonicalError::from_code(&code, extracted.clone());
    let retryable = match status_code {
        Some(408 | 429 | 500..=599) => true,
        Some(400..=499) => false,
        _ => canonical.retryable,
    };
    json!({
        "code": canonical.code,
        "category": canonical.category,
        "retryable": retryable,
        "recovery_action": canonical.recovery_action,
        "user_message": if extracted.is_empty() { canonical.user_message } else { extracted },
        "is_image_input_unsupported": is_image_unsupported,
        "is_context_overflow": is_context_overflow,
        "recommended_context_window": recommended_context_window,
        "default_context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation_and_error_classification_are_authoritative() {
        assert_eq!(validate_remote_endpoint_url("https://api.openai.com/v1/")["valid"], true);
        assert_eq!(validate_remote_endpoint_url("http://127.0.0.1:8080/v1")["is_loopback"], true);
        assert_eq!(validate_remote_endpoint_url("https://user:pass@api.openai.com/v1")["valid"], false);
        assert_eq!(validate_remote_endpoint_url("https://api.openai.com/v1#frag")["valid"], false);
        assert_eq!(validate_remote_endpoint_url("ftp://example.com")["valid"], false);

        let img_err = classify_provider_error_json(
            Some(400),
            r#"{"error":{"message":"model does not support image_url"}}"#,
            None,
        );
        assert_eq!(img_err["is_image_input_unsupported"], true);
        assert_eq!(img_err["retryable"], false);

        let rl_err = classify_provider_error_json(Some(429), "rate limit exceeded", None);
        assert_eq!(rl_err["retryable"], true);
    }

    #[test]
    fn absent_modalities_default_image_input_true_while_explicit_text_only_is_false() {
        let raw = br#"{"data":[
            {"id":"gpt-6-luna","supported_parameters":["tools","reasoning"]},
            {"id":"text-only-7b","modalities":["text"],"tool_call":true}
        ]}"#;
        let models = parse_provider_models_catalog(raw, "openai_responses").unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["execution_capabilities"]["imageInput"], true);
        assert_eq!(models[0]["execution_capabilities"]["reasoning"], true);
        assert_eq!(models[1]["execution_capabilities"]["imageInput"], false);
    }

    #[test]
    fn props_enrichment_sets_vision_reasoning_and_limits() {
        let raw = br#"{"data":[{"id":"local-qwen"}]}"#;
        let mut models = parse_provider_models_catalog(raw, "chat_completions").unwrap();
        let props = br#"{
            "chat_template_caps": {"supports_preserve_reasoning": true, "supports_tool_calls": true},
            "modalities": {"vision": true},
            "default_generation_settings": {"n_ctx": 131072, "params": {"n_predict": 8192}}
        }"#;
        enrich_catalog_with_props(&mut models, props);
        assert_eq!(models[0]["context_window"], 131072);
        assert_eq!(models[0]["output_limit"], 8192);
        assert_eq!(models[0]["execution_capabilities"]["imageInput"], true);
        assert_eq!(models[0]["execution_capabilities"]["reasoning"], true);
    }

    #[test]
    fn models_dev_and_codex_cache_enrichment_fills_missing_context_windows() {
        let models_dev_raw = br#"{
            "openai": {
                "models": {
                    "gpt-6.1-sol": {
                        "id": "gpt-6.1-sol",
                        "limit": {"context": 1050000, "input": 922000, "output": 128000},
                        "modalities": {"input": ["text", "image", "pdf"]},
                        "reasoning": true,
                        "tool_call": true,
                        "temperature": false
                    }
                }
            },
            "anthropic": {
                "models": {
                    "claude-opus-4-7": {
                        "id": "claude-opus-4-7",
                        "limit": {"context": 1000000, "output": 128000},
                        "modalities": {"input": ["text", "image", "pdf"]},
                        "reasoning": true,
                        "tool_call": true
                    }
                }
            }
        }"#;
        let codex_raw = br#"{
            "models": [
                {
                    "slug": "gpt-6.1-terra",
                    "context_window": 500000,
                    "input_modalities": ["text", "image"],
                    "supported_reasoning_levels": [{"effort": "medium"}, {"effort": "max"}]
                },
                {
                    "slug": "gpt-6.1-sol",
                    "context_window": 500000,
                    "input_modalities": ["text", "image"],
                    "supported_reasoning_levels": [{"effort": "medium"}, {"effort": "high"}]
                }
            ]
        }"#;
        let mut map = parse_models_dev_registry(models_dev_raw).unwrap();
        for (k, v) in parse_codex_models_cache(codex_raw).unwrap() {
            map.entry(k)
                .and_modify(|e| merge_metadata(e, v.clone()))
                .or_insert(v);
        }

        let openai_models_raw = br#"{"data":[
            {"id":"gpt-6.1-terra"},
            {"id":"gpt-6.1-sol"},
            {"id":"custom-explicit","context_window":32768}
        ]}"#;
        let mut catalog = parse_provider_models_catalog(openai_models_raw, "openai_responses").unwrap();
        enrich_catalog_entries_from_map(&mut catalog, "https://api.openai.com/v1", &map);

        assert_eq!(catalog[0]["context_window"], 500_000);
        assert_eq!(catalog[0]["reasoning_levels"], json!(["medium", "max"]));
        assert_eq!(catalog[1]["context_window"], 1_050_000);
        assert_eq!(catalog[1]["output_limit"], 128_000);
        assert_eq!(catalog[1]["reasoning_levels"], json!(["medium", "high"]));
        // Provider-explicit context_window must NEVER be overwritten!
        assert_eq!(catalog[2]["context_window"], 32_768);

        let claude = lookup_metadata_in_map(&map, "https://api.anthropic.com/v1", "claude-opus-4-7").unwrap();
        assert_eq!(claude.context_window, Some(1_000_000));
        assert_eq!(claude.output_limit, Some(128_000));
    }

    #[test]
    fn parse_provider_models_catalog_extracts_reasoning_from_gemini_anthropic_and_openai() {
        // 1. Gemini `/v1beta/models` format (`models` array, `thinking`, `inputTokenLimit`, `outputTokenLimit`)
        let gemini_raw = br#"{
            "models": [
                {
                    "name": "models/gemini-4-neon",
                    "displayName": "Gemini 4 Neon",
                    "thinking": true,
                    "inputTokenLimit": 1048576,
                    "outputTokenLimit": 65536
                },
                {
                    "name": "models/gemini-embedding-2",
                    "displayName": "Gemini Embedding 2",
                    "thinking": false,
                    "inputTokenLimit": 8192
                }
            ]
        }"#;
        let gemini_catalog = parse_provider_models_catalog(gemini_raw, "gemini").unwrap();
        assert_eq!(gemini_catalog.len(), 2);
        assert_eq!(gemini_catalog[0]["model_id"], "gemini-4-neon");
        assert_eq!(gemini_catalog[0]["context_window"], 1_048_576);
        assert_eq!(gemini_catalog[0]["output_limit"], 65_536);
        assert_eq!(gemini_catalog[0]["execution_capabilities"]["reasoning"], true);
        assert_eq!(gemini_catalog[1]["execution_capabilities"]["reasoning"], false);

        // 2. Anthropic `/v1/models` format (`capabilities.thinking.supported`)
        let anthropic_raw = br#"{
            "data": [
                {
                    "id": "claude-sonnet-5-5",
                    "display_name": "Claude Sonnet 5.5",
                    "capabilities": { "thinking": { "supported": true } }
                },
                {
                    "id": "claude-legacy-fast",
                    "display_name": "Claude Legacy Fast",
                    "capabilities": { "thinking": { "supported": false } }
                }
            ]
        }"#;
        let anthropic_catalog = parse_provider_models_catalog(anthropic_raw, "anthropic").unwrap();
        assert_eq!(anthropic_catalog[0]["execution_capabilities"]["reasoning"], true);
        assert_eq!(anthropic_catalog[1]["execution_capabilities"]["reasoning"], false);

        // 3. Ingesting live provider `/models` JSON immediately drives `resolve_reasoning_capability`
        //    and `resolve_model_output_limit` even for unknown brand-new model names!
        let custom_raw = br#"{
            "data": [
                {
                    "id": "brand-new-model-2027-alpha",
                    "context_window": 2000000,
                    "max_output_tokens": 131072,
                    "supported_reasoning_levels": ["low", "high", "xhigh"]
                }
            ]
        }"#;
        ingest_provider_models_json("https://api.example-provider.test/v1", "responses", custom_raw);
        let (has_reasoning, levels) = resolve_reasoning_capability(
            None,
            "https://api.example-provider.test/v1",
            "brand-new-model-2027-alpha",
            false,
            &[],
            false,
        );
        assert!(has_reasoning);
        assert_eq!(levels, vec!["low", "high", "xhigh"]);
        assert_eq!(
            resolve_model_output_limit(
                None,
                "https://api.example-provider.test/v1",
                "brand-new-model-2027-alpha",
                false,
            ),
            Some(131_072)
        );
    }
}
