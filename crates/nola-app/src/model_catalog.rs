// SPDX-License-Identifier: AGPL-3.0-only
//! Core-owned provider model catalog discovery parser, `/props` enricher, and
//! default execution capability policy shared across all Nola platforms.

use crate::json_args::JsonValueExt;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use nola_types::ModelCapabilities;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(crate) fn wire_protocol(raw: &str) -> &'static str {
    model_protocol(raw).as_str()
}

pub(crate) fn model_protocol(raw: &str) -> nola_types::ModelProtocol {
    if raw.trim().eq_ignore_ascii_case("gemini_generate_content") {
        return nola_types::ModelProtocol::Gemini;
    }
    nola_types::ModelProtocol::parse(raw).unwrap_or(nola_types::ModelProtocol::OpenAiChat)
}

pub(crate) fn normalize_execution_capabilities(raw: Option<&Value>, model_id: &str) -> Value {
    let inferred = infer_model_capabilities(model_id, None);
    let Some(obj) = raw.and_then(Value::as_object) else {
        return json!({
            "toolCalls": inferred.tool_calls, "imageInput": inferred.image_input,
            "imageGeneration": inferred.image_generation, "image_generation": inferred.image_generation,
            "videoGeneration": inferred.video_generation, "video_generation": inferred.video_generation,
            "reasoning": inferred.reasoning, "samplingParameters": inferred.sampling_parameters,
            "chatOutputTokenField": "auto"
        });
    };
    let tool_calls = obj.bool_any(&["toolCalls", "tool_calls"]).unwrap_or(inferred.tool_calls);
    let image_input = obj.bool_any(&["imageInput", "image_input"]).unwrap_or(inferred.image_input);
    let image_gen = obj.bool_any(&["imageGeneration", "image_generation"]).unwrap_or(inferred.image_generation);
    let video_gen = obj.bool_any(&["videoGeneration", "video_generation"]).unwrap_or(inferred.video_generation);
    let reasoning = obj.bool_any(&["reasoning"]).unwrap_or(inferred.reasoning);
    let sampling = obj.bool_any(&["samplingParameters", "sampling_parameters"]).unwrap_or(inferred.sampling_parameters);
    let mut out = serde_json::Map::from_iter([
        ("toolCalls".into(), json!(tool_calls)),
        ("imageInput".into(), json!(image_input)),
        ("imageGeneration".into(), json!(image_gen)),
        ("image_generation".into(), json!(image_gen)),
        ("videoGeneration".into(), json!(video_gen)),
        ("video_generation".into(), json!(video_gen)),
        ("reasoning".into(), json!(reasoning)),
        ("samplingParameters".into(), json!(sampling)),
    ]);
    if obj.bool_any(&["samplingRequiresNoReasoning", "sampling_requires_no_reasoning"]).unwrap_or(false) && sampling && reasoning {
        out.insert("samplingRequiresNoReasoning".into(), json!(true));
    }
    if let Some(field) = obj.str_any(&["chatOutputTokenField", "chat_output_token_field"])
        .filter(|f| matches!(*f, "auto" | "max_tokens" | "max_completion_tokens"))
    {
        out.insert("chatOutputTokenField".into(), json!(field));
    }
    Value::Object(out)
}

/// File-declared connections keep only their assessment data in the database.
pub(crate) fn assessments(store: &nola_store::Store, id: &str, record: Option<&Value>) -> Value {
    match record {
        Some(row) => row.get("capability_assessments")
            .or_else(|| row.pointer("/document/capability_assessments")).cloned(),
        None => store.get_module_record::<Value>("model_assessments", id).ok().flatten(),
    }.filter(Value::is_array).unwrap_or_else(|| json!([]))
}

pub(crate) fn set_assessment(rows: &mut Vec<Value>, model: &str, protocol: &str, field: &str, value: Value) {
    let proto = wire_protocol(protocol);
    if let Some(index) = rows.iter().position(|a| {
        a["model_id"] == model && a["protocol"].as_str().map(wire_protocol) == Some(proto)
    }) {
        rows[index][field] = value;
        if rows[index]["evidence"].is_null() && rows[index]["user_override"].is_null() {
            rows.remove(index);
        }
    } else if !value.is_null() {
        let mut row = json!({"model_id": model, "protocol": protocol, "user_override": null, "evidence": null});
        row[field] = value;
        rows.push(row);
    }
}

pub(crate) fn save_assessment(
    store: &nola_store::Store, id: &str, model: &str, protocol: &str, field: &str, value: Value, ts: i64,
    expected_revision: Option<i64>,
) -> Result<Option<Value>, (&'static str, String)> {
    store.with_write_tx(|tx| {
        let mut record = tx.get_module_record::<Value>("model_connection", id)?;
        let revision = match &record {
            Some(c) => c.i64_any(&["revision"]),
            None => tx.get_kv(&format!("model_conn_selections:{id}"))?.and_then(|v| v.i64_any(&["revision"])),
        }.unwrap_or(1);
        if expected_revision.is_some_and(|expected| expected != revision) || revision == i64::MAX {
            return Ok(Err(("revision_conflict", json!({
                "scope_id": id, "expected_revision": expected_revision, "actual_revision": revision
            }).to_string())));
        }
        let mut rows = match &record {
            Some(conn) => conn.get("capability_assessments").cloned(),
            None => tx.get_module_record::<Value>("model_assessments", id)?,
        }.filter(|v| !v.is_null()).unwrap_or_else(|| json!([]));
        let list = rows.as_array_mut().ok_or_else(|| nola_store::StoreError::Other("invalid model assessments".into()))?;
        set_assessment(list, model, protocol, field, value);
        if let Some(conn) = record.as_mut() {
            conn["capability_assessments"] = rows;
            conn["updated_at_ms"] = json!(ts);
            if field == "user_override" { conn["revision"] = json!(revision + 1); }
            tx.put_module_record("model_connection", id, conn)?;
        } else {
            tx.put_module_record("model_assessments", id, &rows)?;
        }
        Ok(Ok(record))
    }).map_err(|err| ("storage_error", err.to_string()))?
}

pub(crate) struct ProfileCatalog<'a> {
    pub entry: &'a Value,
    execution: Value,
    pub reasoning: Option<Value>,
}

type CatalogRows<'a> = HashMap<(&'static str, &'a str), &'a Value>;

/// Build once per connection, even when projecting hundreds of enabled profiles.
pub(crate) struct ProfileIndex<'a> {
    pub connection: &'a Value,
    entries: CatalogRows<'a>,
    assessments: CatalogRows<'a>,
}

impl<'a> ProfileIndex<'a> {
    pub fn new(conn: &'a Value) -> Self {
        let default = conn.pointer("/protocols/0").and_then(Value::as_str)
            .or_else(|| conn.str_any(&["protocol"])).unwrap_or("chat_completions");
        let index = |rows: &'a Value| {
            let mut by_key = CatalogRows::new();
            for row in rows.as_array().into_iter().flatten() {
                if let Some(id) = row.str_non_empty(&["model_id", "id"]) {
                    by_key.entry((wire_protocol(row.str_or(&["protocol"], default)), id)).or_insert(row);
                }
            }
            by_key
        };
        Self {
            connection: conn,
            entries: index(&conn["catalog"]["models"]),
            assessments: index(&conn["capability_assessments"]),
        }
    }

    pub fn resolve(&self, model: &str, protocol: &str) -> ProfileCatalog<'a> {
        let protocol = wire_protocol(protocol);
        let entry = self.entries.get(&(protocol, model)).copied().unwrap_or(&Value::Null);
        let raw = self.assessments.get(&(protocol, model)).copied()
            .and_then(|v| v.get("user_override")).filter(|v| v.is_object())
            .or_else(|| entry.get("execution_capabilities"));
        let execution = normalize_execution_capabilities(raw, model);
        let reasoning = (execution["reasoning"] == true).then(|| {
            let responses = matches!(protocol, "responses" | "siwc_responses");
            if let Some(budgets) = entry.get("thinking_budgets").filter(|v| v.is_array() && !responses) {
                return json!({"control": "budget", "budgets": budgets, "efforts": [], "responses": false});
            }
            let mut efforts: Vec<_> = entry.arr_any(&["reasoning_levels"]).into_iter().flatten()
                .filter_map(Value::as_str)
                .filter(|s| matches!(*s, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"))
                .collect();
            if efforts.is_empty() { efforts = vec!["none", "low", "medium", "high"]; }
            json!({"control": "effort", "efforts": efforts, "responses": responses})
        });
        ProfileCatalog { entry, execution, reasoning }
    }
}

impl ProfileCatalog<'_> {
    pub fn apply(&self, source: &mut serde_json::Map<String, Value>) {
        source.insert("executionCapabilities".into(), self.execution.clone());
        match &self.reasoning {
            Some(control) => { source.insert("reasoning".into(), control.clone()); }
            None => { source.remove("reasoning"); }
        }
        if let Some(summary) = self.entry.bool_any(&["summary_supported"]) {
            source.insert("reasoningSummarySupported".into(), json!(summary));
        }
    }

    pub fn parameters(&self, existing: Option<&str>) -> String {
        let mut params = match existing.filter(|s| !s.trim().is_empty()) {
            Some(raw) => match serde_json::from_str::<Value>(raw) {
                Ok(Value::Object(map)) => map,
                _ => return raw.to_owned(),
            },
            None => serde_json::Map::new(),
        };
        for (key, field, alias) in [
            ("maxContextLength", "context_window", "context_window"),
            ("maxOutputTokens", "output_limit", "max_output_tokens"),
        ] {
            if !params.contains_key(alias) && !params.contains_key(key) {
                if let Some(value) = self.entry.u64_any(&[field]) {
                    params.insert(key.into(), json!(value));
                }
            }
        }
        Value::Object(params).to_string()
    }
}

/// What a model makes instead of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind { Image, Video }

/// Read from the name of a model what it makes, if a provider does not say so itself.
pub(crate) fn made_by(model_id: &str) -> Option<MediaKind> {
    let id = model_id.trim().to_ascii_lowercase();
    let name = id.rsplit('/').next().unwrap_or(&id);
    let words: Vec<&str> = name.split(|ch: char| !ch.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let one_of = |names: &[&str]| words.iter().any(|word| names.contains(word));
    let begins = |names: &[&str]| words.iter().any(|word| names.iter().any(|name| word.starts_with(name)));
    // These look at pictures and videos.
    if begins(&["embed", "caption", "rerank", "clip", "llava", "videollama"]) || one_of(&["vl", "vlm", "understanding"]) { return None; }
    // Some families make both, and say what for in the name.
    if one_of(&["t2v", "i2v", "r2v", "s2v", "v2v", "kf2v", "vace", "video"]) || begins(&["videoedit"]) { return Some(MediaKind::Video); }
    if one_of(&["t2i", "i2i", "photon"]) || begins(&["image"]) { return Some(MediaKind::Image); }
    const VIDEO: &[&str] = &["sora", "veo", "kling", "seedance", "wan2", "wan3", "wanx2", "vidu", "hailuo", "runway", "gen3", "gen4", "luma", "ray2", "ray3", "pika", "cogvideo"];
    if begins(VIDEO) || ["gen-3", "gen-4", "ray-2", "ray-3", "gemini-omni"].iter().any(|start| name.starts_with(start)) { return Some(MediaKind::Video); }
    const IMAGE: &[&str] = &["dalle", "flux", "sdxl", "sd3", "ideogram", "recraft", "seedream", "seededit", "wanx", "kolors", "midjourney", "hidream", "cogview"];
    let is_image = begins(IMAGE) || ["dall-e", "nano-banana", "stable-diffusion"].iter().any(|part| name.contains(part));
    is_image.then_some(MediaKind::Image)
}

pub fn is_image_generation_model_id(model_id: &str) -> bool { made_by(model_id) == Some(MediaKind::Image) }

pub fn is_video_generation_model_id(model_id: &str) -> bool { made_by(model_id) == Some(MediaKind::Video) }

/// Infer default model capabilities when not explicitly declared.
pub fn infer_model_capabilities(
    model_id: &str,
    declared: Option<&ModelCapabilities>,
) -> ModelCapabilities {
    if let Some(c) = declared { return c.clone(); }
    const REASONING_IDS: &[&str] = &["o1", "o3", "o4"];
    const REASONING_PREFIXES: &[&str] = &[
        "o1-", "o3-", "o4-", "gpt-5", "gpt-6", "qwq", "qwen3", "qwen-3", "qwen3.5",
        "claude-3-7", "claude-3.7", "claude-4", "claude-opus-4", "claude-sonnet-4",
        "claude-5", "claude-opus-5", "claude-sonnet-5", "claude-haiku-5",
        "claude-fable", "claude-mythos", "gemini-2.5", "gemini-3", "gemini-4",
        "glm-4.5", "glm-4.6", "glm-4.7", "glm-5", "minimax-m2", "grok-3-mini", "grok-4",
        "gpt-oss", "doubao-seed", "seed-1", "magistral", "ernie-x1",
    ];
    const REASONING_SUBSTRS: &[&str] = &[
        "deepseek-r1", "deepseek-reasoner", "deepseek-v3.2", "deepseek-flash",
        "deepseek-v4", "kimi-k2.5", "kimi-k2-thinking", "thinking", "-r1",
    ];
    const VISION_SUBSTRS: &[&str] = &[
        "gpt-4o", "gpt-4.1", "gpt-4-vision", "gpt-5", "gpt-6", "o3", "o4-mini",
        "claude-3", "claude-4", "claude-5", "gemini-", "kimi-k2.5",
        "qwen-vl", "qwen2-vl", "qwen2.5-vl", "qwen3-vl", "qvq",
        "glm-4v", "glm-4.5v", "glm-4.6v", "pixtral", "mistral-small-3", "mistral-medium-3",
        "grok-2-vision", "grok-4", "llama-3.2-11b-vision", "llama-3.2-90b-vision",
        "llama-4", "gemma-3", "vision", "-vl",
    ];
    let lower = model_id.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let reasoning = REASONING_IDS.contains(&base)
        || REASONING_PREFIXES.iter().any(|p| base.starts_with(p))
        || REASONING_SUBSTRS.iter().any(|s| base.contains(s));
    let image_input = VISION_SUBSTRS.iter().any(|s| base.contains(s))
        || !base.starts_with("deepseek-");

    ModelCapabilities {
        image_input,
        image_generation: is_image_generation_model_id(model_id),
        video_generation: is_video_generation_model_id(model_id),
        reasoning,
        sampling_parameters: false,
        stream_reasoning: reasoning,
        supported_reasoning_levels: if reasoning {
            vec!["low".into(), "medium".into(), "high".into()]
        } else {
            Vec::new()
        },
        supports_reasoning_summary: reasoning,
        ..Default::default()
    }
}

/// Single authoritative default execution capabilities document exposed to all clients.
pub fn default_execution_capabilities_json() -> Value {
    let d = ModelCapabilities::default();
    json!({
        "toolCalls": d.tool_calls, "imageInput": d.image_input,
        "imageGeneration": d.image_generation, "image_generation": d.image_generation,
        "videoGeneration": d.video_generation, "video_generation": d.video_generation,
        "reasoning": d.reasoning, "samplingParameters": d.sampling_parameters,
        "samplingRequiresNoReasoning": false, "chatOutputTokenField": "auto",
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

fn collect_str_array(val: Option<&Value>, lowercase: bool) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(|s| if lowercase { s.to_ascii_lowercase() } else { s.to_string() })
                .collect()
        })
        .unwrap_or_default()
}

fn build_execution_capabilities(
    modalities: &[String],
    reasoning_supported: Option<bool>,
    reasoning_levels: &[String],
    tool_calls: Option<bool>,
    sampling_parameters: Option<bool>,
    image_generation: Option<bool>,
    video_generation: Option<bool>,
) -> Value {
    if reasoning_supported.is_none() && reasoning_levels.is_empty() && tool_calls.is_none()
        && sampling_parameters.is_none() && image_generation.is_none() && video_generation.is_none() && modalities.is_empty()
    {
        return Value::Null;
    }
    let image_input = modalities.is_empty() || modalities.iter().any(|m| m.eq_ignore_ascii_case("image"));
    let img_gen = image_generation.unwrap_or(false);
    let vid_gen = video_generation.unwrap_or(false);
    json!({
        "toolCalls": tool_calls.unwrap_or(true),
        "imageInput": image_input,
        "imageGeneration": img_gen,
        "image_generation": img_gen,
        "videoGeneration": vid_gen,
        "video_generation": vid_gen,
        "reasoning": reasoning_supported.unwrap_or(!reasoning_levels.is_empty()),
        "samplingParameters": sampling_parameters.unwrap_or(false),
    })
}

/// Parse OpenAI / Anthropic / OpenRouter / llama.cpp `/models` JSON into canonical Core catalog entries.
pub fn parse_provider_models_catalog(raw_json: &[u8], wire_protocol: &str) -> Result<Vec<Value>, String> {
    let root: Value = serde_json::from_slice(raw_json)
        .map_err(|e| format!("invalid model catalog JSON: {e}"))?;
    let models = root.arr_any(&["data", "models"]).ok_or_else(|| {
        "endpoint did not return a valid OpenAI/Anthropic/Gemini model list (expected JSON with 'data' or 'models' array)".to_string()
    })?;
    let mut out = Vec::with_capacity(models.len());
    for entry in models {
        let Some(raw_id) = entry.str_non_empty(&["id", "slug", "name"]) else { continue };
        if let Some(methods) = entry.get("supportedGenerationMethods").and_then(Value::as_array) {
            if !methods.is_empty() && !methods.iter().any(|m| m.as_str().is_some_and(|s| {
                s.eq_ignore_ascii_case("generateContent")
                    || s.eq_ignore_ascii_case("predict")
                    || s.eq_ignore_ascii_case("predictLongRunning")
            })) {
                continue;
            }
        }
        let id = raw_id.strip_prefix("models/").unwrap_or(raw_id);
        let display_name = entry.str_non_empty(&["display_name", "displayName", "title", "name"])
            .map(|s| s.strip_prefix("models/").unwrap_or(s)).unwrap_or(id);

        let mut reasoning_levels: Vec<String> = Vec::new();
        for item in entry.arr_any(&["supported_reasoning_levels", "reasoning_levels"]).into_iter().flatten() {
            if let Some(e) = item.as_str().or_else(|| item.str_any(&["effort"])).map(str::trim).filter(|s| !s.is_empty()) {
                if !reasoning_levels.iter().any(|x| x == e) { reasoning_levels.push(e.to_string()); }
            }
        }

        let limits = entry.get("limit").and_then(Value::as_object);
        let top_provider = entry.get("top_provider").and_then(Value::as_object);
        let architecture = entry.get("architecture").and_then(Value::as_object);
        let meta = entry.get("meta").and_then(Value::as_object);

        let context_window = ["context_window", "context_length", "max_model_len", "inputTokenLimit"]
            .iter().find_map(|k| parse_u64(entry.get(*k)))
            .or_else(|| parse_u64(limits.and_then(|m| m.get("context"))))
            .or_else(|| parse_u64(top_provider.and_then(|m| m.get("context_length"))))
            .or_else(|| parse_u64(meta.and_then(|m| m.get("n_ctx_train"))));

        let output_limit = ["output_limit", "max_output_tokens", "max_completion_tokens", "outputTokenLimit"]
            .iter().find_map(|k| parse_u64(entry.get(*k)))
            .or_else(|| parse_u64(limits.and_then(|m| m.get("output"))))
            .or_else(|| parse_u64(top_provider.and_then(|m| m.get("max_completion_tokens"))));

        let modalities = collect_str_array(
            entry.pointer("/modalities/input")
                .or_else(|| entry.get("modalities"))
                .or_else(|| architecture.and_then(|a| a.get("input_modalities"))),
            false,
        );
        let supported_params: Vec<&str> = entry.arr_any(&["supported_parameters"])
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();

        let tool_calls = parse_bool(entry.get("tool_call"))
            .or_else(|| (!supported_params.is_empty()).then(|| supported_params.contains(&"tools")));
        let supports_reasoning_param = ["reasoning", "include_reasoning", "reasoning_effort"]
            .iter().any(|p| supported_params.contains(p));
        let reasoning_supported = parse_bool(entry.get("reasoning"))
            .or_else(|| parse_bool(entry.get("thinking")))
            .or_else(|| [
                "/capabilities/thinking/supported", "/capabilities/thinking",
                "/capabilities/reasoning/supported", "/capabilities/reasoning", "/reasoning/supported",
            ].iter().find_map(|p| parse_bool(entry.pointer(p))))
            .or(supports_reasoning_param.then_some(true));
        if reasoning_levels.is_empty() && (supports_reasoning_param || reasoning_supported == Some(true)) {
            reasoning_levels = vec!["none".into(), "low".into(), "medium".into(), "high".into()];
        }
        let sampling_parameters = parse_bool(entry.get("temperature"))
            .or_else(|| (!supported_params.is_empty()).then(|| supported_params.contains(&"temperature")));
        let summary_supported = parse_bool(entry.get("summary_supported"));
        let mut output_modalities = collect_str_array(
            entry.pointer("/modalities/output")
                .or_else(|| entry.get("output_modalities"))
                .or_else(|| architecture.and_then(|a| a.get("output_modalities"))),
            false,
        );
        let video_generation = output_modalities.iter().any(|m| m.eq_ignore_ascii_case("video"))
            || parse_bool(entry.get("video_generation")) == Some(true)
            || parse_bool(entry.get("videoGeneration")) == Some(true)
            || entry.get("supportedGenerationMethods").and_then(Value::as_array).is_some_and(|methods| {
                methods.iter().any(|m| m.as_str().is_some_and(|s| s.eq_ignore_ascii_case("predictLongRunning")))
            }) && id.to_ascii_lowercase().contains("veo")
            || is_video_generation_model_id(id);
        let image_generation = !video_generation && (
            output_modalities.iter().any(|m| m.eq_ignore_ascii_case("image"))
            || parse_bool(entry.get("image_generation")) == Some(true)
            || parse_bool(entry.get("imageGeneration")) == Some(true)
            || is_image_generation_model_id(id)
        );
        if output_modalities.is_empty() {
            if video_generation {
                output_modalities = vec!["video".into()];
            } else if image_generation {
                output_modalities = vec!["image".into()];
            }
        }
        let exec_caps = build_execution_capabilities(
            &modalities, reasoning_supported, &reasoning_levels,
            tool_calls, sampling_parameters, image_generation.then_some(true), video_generation.then_some(true),
        );
        out.push(json!({
            "model_id": id, "display_name": display_name, "protocol": wire_protocol,
            "context_window": context_window, "output_limit": output_limit,
            "modalities": modalities, "output_modalities": output_modalities,
            "reasoning_levels": reasoning_levels, "summary_supported": summary_supported,
            "execution_capabilities": exec_caps,
        }));
    }
    Ok(out)
}

/// Enrich parsed catalog entries with llama.cpp / Strata `/props` metadata.
pub fn enrich_catalog_with_props(models: &mut [Value], props_json: &[u8]) {
    let Ok(root) = serde_json::from_slice::<Value>(props_json) else { return };
    let Some(obj) = root.as_object() else { return };
    let template_caps = obj.get("chat_template_caps").and_then(Value::as_object);
    let modalities_obj = obj.get("modalities").and_then(Value::as_object);
    let gen_settings = obj.get("default_generation_settings").and_then(Value::as_object);
    let gen_params = gen_settings.and_then(|g| g.get("params")).and_then(Value::as_object);
    let chat_template = obj.str_or(&["chat_template"], "");
    let model_alias = obj.str_non_empty(&["model_alias"]);

    let supports_reasoning = parse_bool(template_caps.and_then(|c| c.get("supports_preserve_reasoning")))
        .or_else(|| (chat_template.contains("enable_thinking") || chat_template.contains("<think>")).then_some(true));
    let supports_tools = parse_bool(template_caps.and_then(|c| c.get("supports_tool_calls")))
        .or_else(|| parse_bool(template_caps.and_then(|c| c.get("supports_tools"))));
    let supports_vision = parse_bool(modalities_obj.and_then(|m| m.get("vision")));
    let supports_audio = parse_bool(modalities_obj.and_then(|m| m.get("audio"))) == Some(true);
    let props_context = parse_u64(gen_settings.and_then(|g| g.get("n_ctx")));
    let props_output = parse_u64(gen_params.and_then(|p| p.get("n_predict")));

    let model_count = models.len();
    let merge_opt_bool = |existing: Option<bool>, incoming: Option<bool>| match (existing, incoming) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), _) => Some(false),
        (None, other) => other,
    };

    for entry in models.iter_mut() {
        let Some(m) = entry.as_object_mut() else { continue };
        let mid = m.str_or(&["model_id"], "");
        if model_count != 1 && !model_alias.is_some_and(|alias| mid.eq_ignore_ascii_case(alias)) {
            continue;
        }
        if m.get("context_window").is_none_or(Value::is_null) {
            if let Some(ctx) = props_context { m.insert("context_window".into(), json!(ctx)); }
        }
        if m.get("output_limit").is_none_or(Value::is_null) {
            if let Some(out_lim) = props_output { m.insert("output_limit".into(), json!(out_lim)); }
        }
        let mut modalities = collect_str_array(m.get("modalities"), false);
        if let Some(vision) = supports_vision {
            if modalities.is_empty() { modalities.push("text".into()); }
            if vision && !modalities.iter().any(|x| x == "image") { modalities.push("image".into()); }
        }
        if supports_audio {
            if modalities.is_empty() { modalities.push("text".into()); }
            if !modalities.iter().any(|x| x == "audio") { modalities.push("audio".into()); }
        }
        m.insert("modalities".into(), json!(modalities));

        let mut levels = collect_str_array(m.get("reasoning_levels"), false);
        if supports_reasoning == Some(true) && levels.is_empty() {
            levels = vec!["none".into(), "low".into(), "medium".into(), "high".into()];
            m.insert("reasoning_levels".into(), json!(levels));
        }

        let existing_caps = m.get("execution_capabilities").and_then(Value::as_object);
        let new_caps = build_execution_capabilities(
            &modalities,
            merge_opt_bool(existing_caps.and_then(|c| c.get("reasoning")).and_then(Value::as_bool), supports_reasoning),
            &levels,
            merge_opt_bool(existing_caps.and_then(|c| c.get("toolCalls")).and_then(Value::as_bool), supports_tools),
            existing_caps.and_then(|c| c.get("samplingParameters")).and_then(Value::as_bool),
            existing_caps.and_then(|c| c.get("imageGeneration").or_else(|| c.get("image_generation"))).and_then(Value::as_bool),
            existing_caps.and_then(|c| c.get("videoGeneration").or_else(|| c.get("video_generation"))).and_then(Value::as_bool),
        );
        if !new_caps.is_null() { m.insert("execution_capabilities".into(), new_caps); }
    }
}

/// Core-owned remote model endpoint URL admission & classification shared across all clients.
pub fn validate_remote_endpoint_url(raw: &str) -> Value {
    let invalid = || json!({"valid": false, "normalized": Value::Null, "is_loopback": false, "is_lan": false});
    let trimmed = raw.trim();
    let Ok(parsed) = url::Url::parse(trimmed) else { return invalid() };
    let valid = matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none();
    if !valid { return invalid(); }
    let normalized = trimmed.trim_end_matches('/').to_string();
    json!({
        "valid": true,
        "normalized": normalized,
        "is_loopback": nola_llm::is_loopback_url(&normalized),
        "is_lan": nola_llm::is_local_or_lan_endpoint(&normalized),
    })
}

/// Core-owned HTTP `/models` + `/props` discovery returning canonical catalog entries.
pub fn discover_provider_models_catalog(
    endpoint: &str, wire_protocol: &str, api_key: &str,
) -> Result<Vec<Value>, String> {
    discover_provider_models_catalog_with_headers(endpoint, wire_protocol, api_key, &BTreeMap::new())
}

pub fn discover_provider_models_catalog_with_headers(
    endpoint: &str, wire_protocol: &str, api_key: &str, headers: &BTreeMap<String, String>,
) -> Result<Vec<Value>, String> {
    let validated = validate_remote_endpoint_url(endpoint);
    if validated["valid"] != true { return Err("invalid remote endpoint URL".into()); }
    let base = validated["normalized"].as_str().unwrap_or(endpoint).trim_end_matches('/');
    let (_, mut models) = crate::model_control::discovery::fetch_with_headers(base, wire_protocol, api_key, headers)?;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_generation: Option<bool>,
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
    let host = reqwest::Url::parse(endpoint.trim()).ok()?.host_str()?.to_ascii_lowercase();
    const SUFFIX_RULES: &[(&str, &str)] = &[
        ("openai.com", "openai"),
        ("anthropic.com", "anthropic"),
        ("googleapis.com", "google"),
        ("deepseek.com", "deepseek"),
        ("openrouter.ai", "openrouter"),
        ("x.ai", "xai"),
        ("mistral.ai", "mistral"),
        ("groq.com", "groq"),
        ("together.xyz", "togetherai"),
        ("fireworks.ai", "fireworks-ai"),
        ("siliconflow.cn", "siliconflow"),
        ("siliconflow.com", "siliconflow"),
        ("volces.com", "volcengine"),
        ("minimaxi.com", "minimax"),
        ("minimax.io", "minimax"),
    ];
    if host == "chatgpt.com" { return Some("openai"); }
    for &(dom, prov) in SUFFIX_RULES {
        if host == dom || host == format!("api.{dom}") || host.ends_with(&format!(".{dom}")) {
            return Some(prov);
        }
    }
    match host.as_str() {
        "api.moonshot.cn" | "api.moonshot.ai" => Some("moonshotai"),
        "open.bigmodel.cn" | "api.z.ai" => Some("zhipuai"),
        h if h.contains("dashscope.aliyuncs.com") || h.contains("dashscope-intl.aliyuncs.com") => Some("alibaba"),
        _ => None,
    }
}

/// Parse `https://models.dev/api.json` into a compact lookup table keyed by
/// `"<provider>/<model_id>"` and canonical unqualified `"<model_id>"`.
pub fn parse_models_dev_registry(raw_json: &[u8]) -> Result<BTreeMap<String, KnownModelMetadata>, String> {
    let root: Value = serde_json::from_slice(raw_json).map_err(|e| format!("invalid models.dev JSON: {e}"))?;
    let providers = root.as_object().ok_or_else(|| "models.dev payload is not a JSON object".to_string())?;
    let mut out: BTreeMap<String, KnownModelMetadata> = BTreeMap::new();
    let mut unqualified_rank: BTreeMap<String, u8> = BTreeMap::new();

    for (provider_key, provider_val) in providers {
        let Some(models_obj) = provider_val.get("models").and_then(Value::as_object) else { continue };
        let prov_lower = provider_key.trim().to_ascii_lowercase();
        let rank = provider_priority_rank(&prov_lower);
        for (model_key, entry) in models_obj {
            let model_id = entry.str_any(&["id"]).unwrap_or(model_key.as_str()).trim();
            if model_id.is_empty() { continue; }
            let limits = entry.get("limit").and_then(Value::as_object);
            let context_window = parse_u64(limits.and_then(|l| l.get("context")))
                .or_else(|| parse_u64(limits.and_then(|l| l.get("input"))))
                .map(|v| v as usize).filter(|&v| v >= 512);
            let output_limit = parse_u64(limits.and_then(|l| l.get("output")))
                .map(|v| v as usize).filter(|&v| v > 0);
            if context_window.is_none() && output_limit.is_none() { continue; }
            let output_has_image = entry.pointer("/modalities/output").and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().filter_map(Value::as_str).any(|s| s.eq_ignore_ascii_case("image")));
            let meta = KnownModelMetadata {
                context_window, output_limit,
                reasoning: parse_bool(entry.get("reasoning")),
                reasoning_levels: Vec::new(),
                modalities: collect_str_array(entry.pointer("/modalities/input"), true),
                tool_calls: parse_bool(entry.get("tool_call")),
                sampling_parameters: parse_bool(entry.get("temperature")),
                image_generation: output_has_image.then_some(true),
            };
            let id_lower = model_id.to_ascii_lowercase();
            out.insert(format!("{prov_lower}/{id_lower}"), meta.clone());
            let bare_id = id_lower.rsplit_once('/').map(|(_, b)| b.to_string()).unwrap_or(id_lower);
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
pub fn parse_codex_models_cache(raw_json: &[u8]) -> Result<BTreeMap<String, KnownModelMetadata>, String> {
    let root: Value = serde_json::from_slice(raw_json).map_err(|e| format!("invalid codex models_cache JSON: {e}"))?;
    let Some(models) = root.arr_any(&["models"]) else { return Ok(BTreeMap::new()) };
    let mut out = BTreeMap::new();
    for entry in models {
        let Some(slug) = entry.str_non_empty(&["slug"]) else { continue };
        let context_window = parse_u64(entry.get("context_window"))
            .or_else(|| parse_u64(entry.get("max_context_window")))
            .map(|v| v as usize).filter(|&v| v >= 512);
        let output_limit = parse_u64(entry.get("max_output_tokens")).map(|v| v as usize).filter(|&v| v > 0);
        let reasoning_levels: Vec<String> = entry.arr_any(&["supported_reasoning_levels"]).into_iter().flatten()
            .filter_map(|item| item.as_str().or_else(|| item.str_any(&["effort"])).map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
            .collect();
        let meta = KnownModelMetadata {
            context_window, output_limit,
            reasoning: (!reasoning_levels.is_empty()).then_some(true),
            reasoning_levels,
            modalities: collect_str_array(entry.get("input_modalities"), true),
            tool_calls: Some(true),
            sampling_parameters: None,
            image_generation: is_image_generation_model_id(slug).then_some(true),
        };
        let lower = slug.to_ascii_lowercase();
        out.insert(format!("openai/{lower}"), meta.clone());
        out.insert(lower, meta);
    }
    Ok(out)
}

fn registry_cache_path() -> PathBuf {
    crate::config::default_home_dir().join("cache").join("model_metadata_registry.json")
}

fn codex_models_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|p| PathBuf::from(p).join(".codex"))
    })?;
    let path = base.join("models_cache.json");
    path.is_file().then_some(path)
}

fn merge_metadata(existing: &mut KnownModelMetadata, overlay: KnownModelMetadata) {
    if existing.context_window.is_none() { existing.context_window = overlay.context_window; }
    if existing.output_limit.is_none() { existing.output_limit = overlay.output_limit; }
    if overlay.reasoning.is_some() { existing.reasoning = overlay.reasoning; }
    if !overlay.reasoning_levels.is_empty() { existing.reasoning_levels = overlay.reasoning_levels; }
    if !overlay.modalities.is_empty() { existing.modalities = overlay.modalities; }
    if existing.tool_calls.is_none() { existing.tool_calls = overlay.tool_calls; }
    if existing.sampling_parameters.is_none() { existing.sampling_parameters = overlay.sampling_parameters; }
    if existing.image_generation.is_none() { existing.image_generation = overlay.image_generation; }
}

fn merge_metadata_entries(dest: &mut BTreeMap<String, KnownModelMetadata>, entries: BTreeMap<String, KnownModelMetadata>) {
    for (k, v) in entries {
        dest.entry(k).and_modify(|existing| merge_metadata(existing, v.clone())).or_insert(v);
    }
}

fn metadata_network_allowed() -> bool {
    let env_true = |k| std::env::var(k).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"));
    !cfg!(test) && !env_true("NOLA_OFFLINE") && !env_true("NOLA_DISABLE_MODELS_DEV")
}

fn fetch_models_dev_registry_live(timeout_secs: u64) -> Option<BTreeMap<String, KnownModelMetadata>> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(timeout_secs.min(3)))
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .user_agent("Nola/2.0").build().ok()?;
    let resp = client.get(MODELS_DEV_API_URL).send().ok()?;
    if !resp.status().is_success() { return None; }
    let bytes = resp.bytes().ok()?;
    (bytes.len() <= 24 * 1024 * 1024).then(|| parse_models_dev_registry(&bytes).ok()).flatten()
}

fn overlay_codex_cache(models: &mut BTreeMap<String, KnownModelMetadata>) {
    let Some(bytes) = codex_models_cache_path().and_then(|p| std::fs::read(&p).ok()) else { return };
    if bytes.len() <= 16 * 1024 * 1024 {
        if let Ok(codex_entries) = parse_codex_models_cache(&bytes) {
            merge_metadata_entries(models, codex_entries);
        }
    }
}

fn ensure_metadata_cache_loaded(allow_network_refresh: bool, timeout_secs: u64) {
    let now = nola_types::now_ms();
    let needs_refresh = {
        let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
        if !guard.loaded_disk {
            guard.loaded_disk = true;
            if let Ok(bytes) = std::fs::read(registry_cache_path()) {
                if let Ok(persisted) = serde_json::from_slice::<PersistedMetadataRegistry>(&bytes) {
                    guard.fetched_at_ms = persisted.fetched_at_ms;
                    merge_metadata_entries(&mut guard.models, persisted.models);
                }
            }
            overlay_codex_cache(&mut guard.models);
        }
        let stale = guard.fetched_at_ms <= 0 || now.saturating_sub(guard.fetched_at_ms) >= METADATA_CACHE_TTL_MS;
        let in_cooldown = guard.last_failed_fetch_ms > 0 && now.saturating_sub(guard.last_failed_fetch_ms) < METADATA_NEGATIVE_COOLDOWN_MS;
        allow_network_refresh && metadata_network_allowed() && stale && !in_cooldown
    };
    if !needs_refresh { return; }

    static REFRESH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    if REFRESH_IN_FLIGHT.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("nola-model-catalog-refresh".into()).spawn(move || {
        struct Guard;
        impl Drop for Guard { fn drop(&mut self) { REFRESH_IN_FLIGHT.store(false, Ordering::Release); } }
        let _guard = Guard;
        if let Some(mut fetched) = fetch_models_dev_registry_live(timeout_secs) {
            let cache_path = registry_cache_path();
            if let Some(parent) = cache_path.parent() { let _ = std::fs::create_dir_all(parent); }
            if let Ok(serialized) = serde_json::to_vec(&PersistedMetadataRegistry { fetched_at_ms: now, models: fetched.clone() }) {
                let tmp = cache_path.with_extension("json.tmp");
                if std::fs::write(&tmp, &serialized).is_ok() { let _ = std::fs::rename(&tmp, &cache_path); }
            }
            overlay_codex_cache(&mut fetched);
            let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
            guard.fetched_at_ms = now;
            merge_metadata_entries(&mut guard.models, fetched);
        } else {
            metadata_cache().write().unwrap_or_else(|e| e.into_inner()).last_failed_fetch_ms = now;
        }
    });
}

/// Look up known model metadata from a parsed registry table by optional endpoint provider & model ID.
pub fn lookup_metadata_in_map(
    map: &BTreeMap<String, KnownModelMetadata>, endpoint: &str, model_id: &str,
) -> Option<KnownModelMetadata> {
    let normalized = model_id.trim().to_ascii_lowercase();
    if normalized.is_empty() { return None; }
    let bare = normalized.rsplit_once('/').map_or(normalized.as_str(), |(_, b)| b);
    let last_two = normalized
        .match_indices('/')
        .rev()
        .nth(1)
        .map(|(idx, _)| &normalized[idx + 1..]);
    if let Some(provider) = infer_provider_from_endpoint(endpoint) {
        if let Some(m) = map.get(&format!("{provider}/{normalized}"))
            .or_else(|| last_two.and_then(|s| map.get(&format!("{provider}/{s}"))))
            .or_else(|| (bare != normalized).then(|| map.get(&format!("{provider}/{bare}"))).flatten())
        {
            return Some(m.clone());
        }
    }
    map.get(&normalized)
        .or_else(|| last_two.and_then(|s| map.get(s)))
        .or_else(|| map.get(bare))
        .cloned()
}

/// Look up known metadata for `(endpoint, model_id)` using the Core compact cache.
pub fn lookup_known_model_metadata(
    endpoint: &str, model_id: &str, allow_network_refresh: bool,
) -> Option<KnownModelMetadata> {
    ensure_metadata_cache_loaded(allow_network_refresh, 3);
    lookup_metadata_in_map(&metadata_cache().read().unwrap_or_else(|e| e.into_inner()).models, endpoint, model_id)
}

fn lookup_for_resolution(endpoint: &str, model_id: &str, allow_network_refresh: bool) -> Option<KnownModelMetadata> {
    if model_id.trim().is_empty() { return None; }
    let is_local = !endpoint.trim().is_empty() && nola_llm::is_loopback_url(endpoint);
    lookup_known_model_metadata(endpoint, model_id, allow_network_refresh && !is_local)
}

/// Authoritative Core context-window resolution chain.
pub fn resolve_model_context_window(
    configured: Option<usize>, endpoint: &str, model_id: &str, allow_network_refresh: bool,
) -> usize {
    if let Some(w) = configured.filter(|&v| v >= 512) {
        return nola_types::resolve_context_window(Some(w));
    }
    if let Some(w) = lookup_for_resolution(endpoint, model_id, allow_network_refresh)
        .and_then(|m| m.context_window).filter(|&v| v >= 512)
    {
        return nola_types::resolve_context_window(Some(w));
    }
    nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS
}

/// Resolve whether sampling parameters (`temperature`, `top_p`, `top_k`) should be enabled on a route.
pub fn resolve_sampling_parameters_capability(
    explicit_caps: Option<&ModelCapabilities>, endpoint: &str, model_id: &str,
    has_explicit_sampling_value: bool, allow_network_refresh: bool,
) -> bool {
    if let Some(caps) = explicit_caps { return caps.sampling_parameters; }
    lookup_for_resolution(endpoint, model_id, allow_network_refresh)
        .and_then(|m| m.sampling_parameters)
        .unwrap_or(has_explicit_sampling_value)
}

/// Resolve whether reasoning (and its supported effort levels) should be enabled on a route.
pub fn resolve_reasoning_capability(
    explicit_caps: Option<&ModelCapabilities>, endpoint: &str, model_id: &str,
    fallback_reasoning: bool, fallback_levels: &[String], allow_network_refresh: bool,
) -> (bool, Vec<String>) {
    if let Some(caps) = explicit_caps {
        return (caps.reasoning, caps.supported_reasoning_levels.clone());
    }
    if let Some(meta) = lookup_for_resolution(endpoint, model_id, allow_network_refresh) {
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
        if !meta.reasoning_levels.is_empty() { return (true, meta.reasoning_levels); }
    }
    (fallback_reasoning, fallback_levels.to_vec())
}

/// Resolve max output tokens from explicit config or provider/registry metadata (`output_limit`).
pub fn resolve_model_output_limit(
    configured: Option<usize>, endpoint: &str, model_id: &str, allow_network_refresh: bool,
) -> Option<usize> {
    configured.filter(|&v| v > 0).or_else(|| {
        lookup_for_resolution(endpoint, model_id, allow_network_refresh)
            .and_then(|m| m.output_limit).filter(|&v| v > 0)
    })
}

/// Ingest a live provider `/models` JSON response into the in-memory metadata cache.
pub fn ingest_provider_models_json(endpoint: &str, wire_protocol: &str, raw_json: &[u8]) {
    if let Ok(entries) = parse_provider_models_catalog(raw_json, wire_protocol) {
        ingest_catalog(endpoint, &entries);
    }
}

pub(crate) fn ingest_catalog(endpoint: &str, entries: &[Value]) {
    if entries.is_empty() { return; }
    let provider_prefix = infer_provider_from_endpoint(endpoint);
    let mut guard = metadata_cache().write().unwrap_or_else(|e| e.into_inner());
    for entry in entries {
        let Some(model_id) = entry.str_non_empty(&["model_id", "id"]) else { continue };
        let exec_caps = entry.get("execution_capabilities");
        let reasoning_levels = collect_str_array(entry.get("reasoning_levels"), false);
        let reasoning = exec_caps.and_then(|c| parse_bool(c.get("reasoning")))
            .or_else(|| (!reasoning_levels.is_empty()).then_some(true));
        let meta = KnownModelMetadata {
            context_window: parse_u64(entry.get("context_window")).map(|v| v as usize).filter(|&v| v >= 512),
            output_limit: parse_u64(entry.get("output_limit")).map(|v| v as usize).filter(|&v| v > 0),
            reasoning,
            reasoning_levels,
            modalities: collect_str_array(entry.get("modalities"), true),
            tool_calls: exec_caps.and_then(|c| parse_bool(c.get("toolCalls"))),
            sampling_parameters: exec_caps.and_then(|c| parse_bool(c.get("samplingParameters"))),
            image_generation: exec_caps.and_then(|c| parse_bool(c.get("imageGeneration").or_else(|| c.get("image_generation")))),
        };
        let id_lower = model_id.to_ascii_lowercase();
        let bare = id_lower.rsplit_once('/').map(|(_, b)| b.to_string()).unwrap_or_else(|| id_lower.clone());
        let mut keys = vec![id_lower.clone()];
        if let Some(prov) = provider_prefix { keys.push(format!("{prov}/{id_lower}")); }
        if bare != id_lower { keys.push(bare); }
        for key in keys {
            guard.models.entry(key)
                .and_modify(|existing| merge_metadata(existing, meta.clone()))
                .or_insert_with(|| meta.clone());
        }
    }
}

/// Fill ONLY missing metadata fields on discovered catalog entries from a supplied lookup map.
pub fn enrich_catalog_entries_from_map(
    models: &mut [Value], endpoint: &str, map: &BTreeMap<String, KnownModelMetadata>,
) {
    for entry in models.iter_mut() {
        let Some(obj) = entry.as_object_mut() else { continue };
        let Some(model_id) = obj.str_any(&["model_id", "id"]).map(ToString::to_string) else { continue };
        if let Some(meta) = lookup_metadata_in_map(map, endpoint, &model_id) {
            if obj.get("context_window").is_none_or(Value::is_null) {
                if let Some(cw) = meta.context_window { obj.insert("context_window".into(), json!(cw)); }
            }
            if obj.get("output_limit").is_none_or(Value::is_null) {
                if let Some(ol) = meta.output_limit { obj.insert("output_limit".into(), json!(ol)); }
            }
            if obj.arr_any(&["modalities"]).is_none_or(Vec::is_empty) && !meta.modalities.is_empty() {
                obj.insert("modalities".into(), json!(meta.modalities));
            }
            if obj.arr_any(&["reasoning_levels"]).is_none_or(Vec::is_empty) && !meta.reasoning_levels.is_empty() {
                obj.insert("reasoning_levels".into(), json!(meta.reasoning_levels));
            }
            if obj.get("execution_capabilities").is_none_or(Value::is_null) {
                let caps = build_execution_capabilities(
                    &meta.modalities, meta.reasoning, &meta.reasoning_levels,
                    meta.tool_calls, meta.sampling_parameters, meta.image_generation, None,
                );
                if !caps.is_null() { obj.insert("execution_capabilities".into(), caps); }
            }
        }
        if obj.get("execution_capabilities").is_none_or(Value::is_null) {
            let inferred = infer_model_capabilities(&model_id, None);
            obj.insert("execution_capabilities".into(), json!({
                "toolCalls": inferred.tool_calls,
                "imageInput": inferred.image_input,
                "reasoning": inferred.reasoning,
                "samplingParameters": inferred.sampling_parameters,
            }));
        }
    }
}

/// Enrich discovered provider catalog entries with missing fields from Core's metadata cache.
pub fn enrich_catalog_with_known_metadata(
    models: &mut [Value], endpoint: &str, allow_network_refresh: bool,
) {
    ensure_metadata_cache_loaded(allow_network_refresh, 6);
    enrich_catalog_entries_from_map(models, endpoint, &metadata_cache().read().unwrap_or_else(|e| e.into_inner()).models);
}

/// Core-owned canonical error classification.
pub fn classify_provider_error_json(status_code: Option<u16>, raw_body: &str, code_hint: Option<&str>) -> Value {
    classify_provider_error_with_context_json(status_code, raw_body, code_hint, None)
}

/// Same as `classify_provider_error_json`, additionally computing `recommended_context_window`.
pub fn classify_provider_error_with_context_json(
    status_code: Option<u16>, raw_body: &str, code_hint: Option<&str>, current_context_window: Option<usize>,
) -> Value {
    let extracted = nola_llm::extract_provider_error_message(raw_body);
    let llm_err = match status_code {
        Some(status) => nola_llm::LlmError::Status { status, body: raw_body.to_string() },
        None => nola_llm::LlmError::Wire(raw_body.to_string()),
    };
    let is_image_unsupported = nola_llm::is_image_input_unsupported_error(&llm_err);
    let is_context_overflow = matches!(status_code, Some(400 | 413) | None)
        && nola_types::is_context_overflow_message(raw_body);
    let recommended_context_window = is_context_overflow.then(|| {
        nola_types::next_context_window_on_overflow(
            nola_types::resolve_context_window(current_context_window),
            Some(raw_body),
        )
    });
    let code = if let Some(c) = code_hint.filter(|s| !s.trim().is_empty()) {
        c.trim()
    } else if is_context_overflow {
        "context_length_exceeded"
    } else if is_image_unsupported {
        "image_input_unsupported"
    } else {
        match status_code {
            Some(401) => "unauthorized",
            Some(403) => "forbidden",
            Some(404) => "not_found",
            Some(408) => "model_timeout",
            Some(429) => "rate_limited",
            Some(500..=599) => "provider_unavailable",
            Some(400..=499) => "invalid_request",
            _ => "network_error",
        }
    };
    let canonical = nola_types::CanonicalError::from_code(code, extracted.clone());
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

pub(crate) fn perform_text_generation_probe(
    client: nola_llm::LlmClient, conn_id: &str, base_url: &str, proto_str: &str, model_id: &str, api_key: &str,
) -> Result<(), nola_llm::LlmError> {
    use nola_types::{ModelProtocol, ModelRouteConfig};
    let protocol = match ModelProtocol::parse(proto_str) {
        Some(ModelProtocol::AntigravityAcp) => return Err(nola_llm::LlmError::Wire("invalid HTTP protocol".into())),
        Some(p) => p,
        None if proto_str == "gemini_generate_content" => ModelProtocol::Gemini,
        None => return Err(nola_llm::LlmError::Wire("invalid HTTP protocol".into())),
    };
    let mut capabilities = ModelCapabilities::default();
    let lower = model_id.trim().trim_start_matches("models/").to_ascii_lowercase();
    let inferred_reasoning = infer_model_capabilities(model_id, None).reasoning
        || ["qwen3", "qwq", "gpt-oss"].iter().any(|k| lower.contains(k));
    let (probe_output_tokens, reasoning_effort) = if protocol == ModelProtocol::Gemini {
        let is_thinking = ["gemini-2.5", "gemini-2.0-flash-thinking", "gemini-3", "gemini-4"]
            .iter().any(|k| lower.contains(k));
        capabilities.reasoning = is_thinking;
        (512, is_thinking.then(|| "none".to_string()))
    } else if inferred_reasoning {
        capabilities.reasoning = true;
        let effort = matches!(protocol, ModelProtocol::OpenAiResponses | ModelProtocol::SiwcResponses)
            .then(|| "low".to_string());
        (1024, effort)
    } else {
        (256, None)
    };
    let route = ModelRouteConfig {
        connection_id: conn_id.to_string(),
        endpoint: base_url.to_string(),
        protocol,
        api_key: api_key.to_string(),
        model: model_id.to_string(),
        context_window: 32_768,
        compact_threshold_tokens: None,
        max_output_tokens: Some(probe_output_tokens),
        temperature: None, top_p: None, top_k: None,
        reasoning_effort,
        prompt_cache_key: None,
        capabilities,
        headers: Default::default(),
        data_tier: None, generation: Default::default(),
    };
    let req = nola_types::StructuredModelRequest {
        frozen_system_prefix: vec![nola_types::FrozenSystemBlock { id: "probe".into(), text: "Reply with OK.".into() }],
        prefix_stable_tools: Vec::new(),
        history: vec![nola_types::HistoryMessage::User { content: "ping".into(), media: Vec::new() }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: probe_output_tokens,
        json_schema: None,
    };
    let response = client.with_max_retries(0).with_max_timeout_retries(0)
        .complete(&route, &req, false, &mut |_| {})?;
    let has_text = !response.content.trim().is_empty();
    let has_reasoning = response.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty());
    if !has_text && !has_reasoning {
        return Err(nola_llm::LlmError::Wire("no visible text in probe response".into()));
    }
    Ok(())
}
