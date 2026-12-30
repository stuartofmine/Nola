// SPDX-License-Identifier: AGPL-3.0-only
//! Google Gemini Generative Language wire adapter (`gemini`).
//!
//! Guarantees:
//! - Immutable `systemInstruction` built exclusively from `frozen_system_prefix`.
//! - Ephemeral tail reminders stay in trailing `user` `contents` (never hoisted to `systemInstruction`).
//! - Consecutive `user` turns (including `functionResponse` + tail reminders) are merged cleanly.
//! - Reports `usage.usage_reported = true` and extracts `thoughtsTokenCount` -> `reasoning_tokens`
//!   and `cachedContentTokenCount` -> `cache_read_tokens`.
//! - Atomically discards truncated `functionCall` parts on `MAX_TOKENS` or safety `ContentFilter`.

use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, HistoryMessage, MediaAttachment, ModelProtocol, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse,
    StructuredModelRequest, TokenUsage,
};
use serde_json::{json, Value};

use crate::adapter::{
    finalize_response, format_tail_reminders, join_frozen_system_prefix,
    normalized_wire_reasoning_effort, BuiltHttpRequest, LlmError, ProtocolMediaLimits,
    ProviderWireAdapter,
};
use crate::streaming::{
    allows_tool_calls, build_continuation, for_each_sse_frame, json_headers, non_empty_string,
    normalized_media_mime, owned_str, str_field, strip_json_keys, u64_field,
    validate_request_media, SseFrame, SseResponseAccumulator,
};

pub struct GeminiAdapter;

const GEMINI_STRIPPED_SCHEMA_KEYS: &[&str] = &[
    "additionalProperties",
    "$schema",
    "$id",
    "$defs",
    "definitions",
    "$comment",
    "default",
    "title",
    "examples",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minProperties",
    "maxProperties",
    "patternProperties",
    "propertyNames",
    "uniqueItems",
    "contentEncoding",
    "contentMediaType",
    "readOnly",
    "writeOnly",
    "deprecated",
    "x-nola-read-only",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeminiThinkingFamily {
    None,
    Budget { min_budget: usize },
    Level {
        supports_minimal: bool,
        supports_medium: bool,
    },
}

fn gemini_thinking_family(model: &str) -> GeminiThinkingFamily {
    let lower = model.trim().trim_start_matches("models/").to_ascii_lowercase();
    if lower.contains("gemini-2.5") {
        let min_budget = if lower.contains("pro") { 128 } else { 0 };
        return GeminiThinkingFamily::Budget { min_budget };
    }
    if lower.contains("gemini-2.0-flash-thinking") {
        return GeminiThinkingFamily::Budget { min_budget: 0 };
    }
    if lower.contains("gemini-1.") || lower.contains("gemini-2.0") || lower == "gemini-pro" {
        return GeminiThinkingFamily::None;
    }
    if lower.contains("gemini-3") || lower.contains("gemini-4") {
        let supports_minimal = lower.contains("flash") || lower.contains("lite");
        let supports_medium =
            supports_minimal || lower.contains("gemini-3.1") || lower.contains("gemini-4");
        return GeminiThinkingFamily::Level {
            supports_minimal,
            supports_medium,
        };
    }
    GeminiThinkingFamily::None
}

fn is_gemini_3_plus(model: &str) -> bool {
    let lower = model.trim().trim_start_matches("models/").to_ascii_lowercase();
    lower.contains("gemini-3") || lower.contains("gemini-4")
}

fn gemini_endpoint(base: &str, model: &str, stream: bool) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    let action = if stream {
        "streamGenerateContent?alt=sse"
    } else {
        "generateContent"
    };
    if trimmed.contains(":generateContent") || trimmed.contains(":streamGenerateContent") {
        let (path_part, query_part) = trimmed.split_once('?').unwrap_or((trimmed, ""));
        let rewritten_path = if stream {
            path_part.replace(":generateContent", ":streamGenerateContent")
        } else {
            path_part.replace(":streamGenerateContent", ":generateContent")
        };
        let filtered_query: Vec<&str> = query_part
            .split('&')
            .filter(|kv| !kv.is_empty() && !kv.eq_ignore_ascii_case("alt=sse"))
            .collect();
        let mut out = rewritten_path;
        if stream {
            if filtered_query.is_empty() {
                out.push_str("?alt=sse");
            } else {
                out.push('?');
                out.push_str(&filtered_query.join("&"));
                out.push_str("&alt=sse");
            }
        } else if !filtered_query.is_empty() {
            out.push('?');
            out.push_str(&filtered_query.join("&"));
        }
        return out;
    }
    let root = if trimmed.is_empty() {
        "https://generativelanguage.googleapis.com"
    } else {
        trimmed
    };
    let (root_path, root_query) = root.split_once('?').unwrap_or((root, ""));
    let root_path = root_path.trim_end_matches('/');
    let clean_model = model.trim().trim_start_matches("models/");
    let base_url = if root_path.ends_with("/v1beta/models") || root_path.ends_with("/v1/models") {
        format!("{root_path}/{clean_model}:{action}")
    } else if root_path.ends_with("/v1beta") || root_path.ends_with("/v1") {
        format!("{root_path}/models/{clean_model}:{action}")
    } else {
        format!("{root_path}/v1beta/models/{clean_model}:{action}")
    };
    let extra_query: Vec<&str> = root_query
        .split('&')
        .filter(|kv| !kv.is_empty() && !kv.eq_ignore_ascii_case("alt=sse"))
        .collect();
    if extra_query.is_empty() {
        base_url
    } else if base_url.contains('?') {
        format!("{base_url}&{}", extra_query.join("&"))
    } else {
        format!("{base_url}?{}", extra_query.join("&"))
    }
}

fn sanitize_gemini_schema_node(val: &mut Value, is_root: bool) {
    let Some(map) = val.as_object_mut() else {
        return;
    };
    for key in GEMINI_STRIPPED_SCHEMA_KEYS {
        map.remove(*key);
    }

    if let Some(const_val) = map.remove("const") {
        if let Some(s) = const_val.as_str() {
            map.entry("type".to_string())
                .or_insert_with(|| Value::String("string".into()));
            map.entry("enum".to_string())
                .or_insert_with(|| json!([s]));
        }
    }

    if let Some(one_of) = map.remove("oneOf") {
        map.entry("anyOf".to_string()).or_insert(one_of);
    }
    if let Some(Value::Array(branches)) = map.remove("anyOf") {
        let mut saw_null = false;
        let mut kept = Vec::new();
        for mut br in branches {
            let is_null_branch = br
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.eq_ignore_ascii_case("null"));
            if is_null_branch {
                saw_null = true;
            } else {
                sanitize_gemini_schema_node(&mut br, false);
                kept.push(br);
            }
        }
        if kept.len() == 1 {
            if let Value::Object(branch_obj) = kept.remove(0) {
                for (k, v) in branch_obj {
                    map.entry(k).or_insert(v);
                }
            }
            if saw_null {
                map.insert("nullable".into(), Value::Bool(true));
            }
        } else if kept.is_empty() {
            map.insert("type".into(), Value::String("string".into()));
            map.insert("nullable".into(), Value::Bool(true));
        } else {
            map.insert("anyOf".into(), Value::Array(kept));
            if saw_null {
                map.insert("nullable".into(), Value::Bool(true));
            }
        }
    }

    if let Some(Value::Array(type_arr)) = map.get("type").cloned() {
        let mut saw_null = false;
        let mut first_type: Option<String> = None;
        for item in type_arr {
            if let Some(t) = item.as_str() {
                if t.eq_ignore_ascii_case("null") {
                    saw_null = true;
                } else if first_type.is_none() {
                    first_type = Some(t.to_string());
                }
            }
        }
        map.insert(
            "type".into(),
            Value::String(first_type.unwrap_or_else(|| "string".into())),
        );
        if saw_null {
            map.insert("nullable".into(), Value::Bool(true));
        }
    }

    if map.get("type").and_then(Value::as_str) == Some("null") {
        map.insert("type".into(), Value::String("string".into()));
        map.insert("nullable".into(), Value::Bool(true));
    }

    if !map.contains_key("type") && !map.contains_key("anyOf") {
        if map.contains_key("properties") {
            map.insert("type".into(), Value::String("object".into()));
        } else if map.contains_key("items") {
            map.insert("type".into(), Value::String("array".into()));
        } else {
            map.insert("type".into(), Value::String("string".into()));
        }
    }

    let type_name = map
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);

    if let Some(Value::Array(enum_vals)) = map.get("enum").cloned() {
        if type_name.as_deref() == Some("string") {
            let string_vals: Vec<Value> = enum_vals
                .into_iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(Value::String(s)),
                    Value::Number(n) => Some(Value::String(n.to_string())),
                    Value::Bool(b) => Some(Value::String(b.to_string())),
                    _ => None,
                })
                .collect();
            if string_vals.is_empty() {
                map.remove("enum");
            } else {
                map.insert("enum".into(), Value::Array(string_vals));
            }
        } else {
            map.remove("enum");
        }
    }

    match type_name.as_deref() {
        Some("array") => {
            if let Some(items) = map.get_mut("items") {
                if items.is_object() {
                    sanitize_gemini_schema_node(items, false);
                } else {
                    *items = json!({ "type": "string" });
                }
            } else {
                map.insert("items".into(), json!({ "type": "string" }));
            }
        }
        Some("object") => {
            let mut prop_keys = Vec::new();
            if let Some(Value::Object(props)) = map.get_mut("properties") {
                for (k, v) in props.iter_mut() {
                    sanitize_gemini_schema_node(v, false);
                    prop_keys.push(k.clone());
                }
            } else {
                map.remove("properties");
            }
            if prop_keys.is_empty() {
                map.remove("properties");
                map.remove("required");
                if !is_root {
                    // Gemini's OpenAPI 3.0 Schema validator rejects nested OBJECT types
                    // with empty/missing `properties` (HTTP 400).
                    map.insert("type".into(), Value::String("string".into()));
                }
            } else if let Some(Value::Array(req_arr)) = map.get("required").cloned() {
                let filtered: Vec<Value> = req_arr
                    .into_iter()
                    .filter(|v| {
                        v.as_str()
                            .is_some_and(|k| prop_keys.iter().any(|pk| pk == k))
                    })
                    .collect();
                if filtered.is_empty() {
                    map.remove("required");
                } else {
                    map.insert("required".into(), Value::Array(filtered));
                }
            }
        }
        _ => {}
    }
}

fn sanitize_gemini_schema(val: &mut Value) {
    strip_json_keys(val, GEMINI_STRIPPED_SCHEMA_KEYS);
    sanitize_gemini_schema_node(val, true);
}

fn has_non_empty_object_properties(val: &Value) -> bool {
    val.get("properties")
        .and_then(Value::as_object)
        .is_some_and(|p| !p.is_empty())
}

fn parse_gemini_function_call(fc: &Value, fallback_idx: usize) -> Option<ModelToolCall> {
    let name = str_field(fc, "name").unwrap_or("").to_string();
    if name.is_empty() {
        return None;
    }
    let arguments = match fc.get("args") {
        Some(v @ Value::Object(_)) => v.clone(),
        _ => json!({}),
    };
    let call_id = owned_str(fc, "id").unwrap_or_else(|| format!("gemini_call_{fallback_idx}"));
    Some(ModelToolCall {
        call_id,
        name,
        arguments,
    })
}

fn push_gemini_cont_part(cont_parts: &mut Vec<Value>, part: &Value) {
    if let Some(add) = part
        .get("text")
        .and_then(|v| v.as_str())
        .filter(|_| part.get("functionCall").is_none() && part.get("thoughtSignature").is_none())
    {
        let is_thought = part.get("thought").and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(last) = cont_parts.last_mut() {
            let last_plain = last.get("text").and_then(|v| v.as_str()).is_some()
                && last.get("functionCall").is_none()
                && last.get("thoughtSignature").is_none()
                && last
                    .get("thought")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    == is_thought;
            if last_plain {
                if let Some(Value::String(prev)) = last.get_mut("text") {
                    prev.push_str(add);
                    return;
                }
            }
        }
    }
    cont_parts.push(part.clone());
}

fn push_or_merge_content(contents: &mut Vec<Value>, role: &str, mut new_parts: Vec<Value>) {
    if new_parts.is_empty() {
        return;
    }
    if let Some(last) = contents.last_mut() {
        if last.get("role").and_then(|v| v.as_str()) == Some(role) {
            if let Some(arr) = last.get_mut("parts").and_then(|v| v.as_array_mut()) {
                arr.append(&mut new_parts);
                return;
            }
        }
    }
    contents.push(json!({
        "role": role,
        "parts": new_parts
    }));
}

fn media_parts(media: &[MediaAttachment]) -> Vec<Value> {
    media
        .iter()
        .map(|att| {
            json!({
                "inlineData": {
                    "mimeType": normalized_media_mime(&att.mime_type),
                    "data": att.bytes_base64
                }
            })
        })
        .collect()
}

fn map_gemini_finish_reason(raw: &str) -> ModelStopReason {
    match raw.to_ascii_uppercase().as_str() {
        "MAX_TOKENS" => ModelStopReason::OutputLimit,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
            ModelStopReason::ContentFilter
        }
        _ => ModelStopReason::Stop,
    }
}

fn parse_gemini_usage(v: Option<&Value>) -> TokenUsage {
    let Some(u) = v else {
        return TokenUsage::default();
    };
    TokenUsage {
        input_tokens: u64_field(u, "promptTokenCount"),
        output_tokens: u64_field(u, "candidatesTokenCount"),
        cache_read_tokens: u64_field(u, "cachedContentTokenCount"),
        cache_write_tokens: 0,
        reasoning_tokens: u64_field(u, "thoughtsTokenCount"),
        usage_reported: true,
    }
}

impl ProviderWireAdapter for GeminiAdapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::Gemini
    }

    fn media_limits(&self) -> ProtocolMediaLimits {
        ProtocolMediaLimits::GEMINI
    }

    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        validate_request_media(self.media_limits(), req, &route.capabilities)?;

        let mut body = serde_json::Map::new();
        let system_text = join_frozen_system_prefix(req);
        if !system_text.is_empty() {
            body.insert(
                "systemInstruction".into(),
                json!({ "parts": [{ "text": system_text }] }),
            );
        }

        let mut contents: Vec<Value> = Vec::new();
        for msg in &req.history {
            match msg {
                HistoryMessage::User { content, media } => {
                    let mut parts = Vec::new();
                    if !content.is_empty() {
                        parts.push(json!({"text": content}));
                    }
                    parts.extend(media_parts(media));
                    push_or_merge_content(&mut contents, "user", parts);
                }
                HistoryMessage::Assistant {
                    content,
                    tool_calls,
                    continuation,
                    ..
                } => {
                    let route_model_norm = route.model.trim().trim_start_matches("models/");
                    let parts = if let Some(cont) = continuation.as_ref().filter(|c| {
                        c.protocol == ModelProtocol::Gemini
                            && c.model.trim().trim_start_matches("models/") == route_model_norm
                            && !c.items.is_empty()
                    }) {
                        cont.items.clone()
                    } else {
                        let mut p = Vec::new();
                        if !content.is_empty() {
                            p.push(json!({"text": content}));
                        }
                        let needs_thought_sig = is_gemini_3_plus(&route.model);
                        for tc in tool_calls {
                            let args = if tc.arguments.is_object() {
                                tc.arguments.clone()
                            } else {
                                json!({})
                            };
                            let mut fc = serde_json::Map::new();
                            if !tc.call_id.is_empty() && !tc.call_id.starts_with("gemini_call_") {
                                fc.insert("id".into(), Value::String(tc.call_id.clone()));
                            }
                            fc.insert("name".into(), Value::String(tc.name.clone()));
                            fc.insert("args".into(), args);
                            let mut part_obj = serde_json::Map::new();
                            part_obj.insert("functionCall".into(), Value::Object(fc));
                            if needs_thought_sig {
                                part_obj.insert(
                                    "thoughtSignature".into(),
                                    Value::String("skip_thought_signature_validator".into()),
                                );
                            }
                            p.push(Value::Object(part_obj));
                        }
                        p
                    };
                    push_or_merge_content(&mut contents, "model", parts);
                }
                HistoryMessage::Tool {
                    call_id,
                    tool_name,
                    payload,
                    is_error,
                    media,
                } => {
                    let mut fr = serde_json::Map::new();
                    if !call_id.is_empty() && !call_id.starts_with("gemini_call_") {
                        fr.insert("id".into(), Value::String(call_id.clone()));
                    }
                    fr.insert("name".into(), Value::String(tool_name.clone()));
                    fr.insert(
                        "response".into(),
                        json!({
                            "output": payload.to_model_string(),
                            "is_error": is_error
                        }),
                    );
                    let mut parts = vec![json!({ "functionResponse": Value::Object(fr) })];
                    parts.extend(media_parts(media));
                    push_or_merge_content(&mut contents, "user", parts);
                }
            }
        }

        if let Some(tail) = format_tail_reminders(&req.ephemeral_tail_reminders) {
            push_or_merge_content(&mut contents, "user", vec![json!({"text": tail})]);
        }
        if contents.is_empty()
            || contents
                .first()
                .and_then(|m| m.get("role"))
                .and_then(|v| v.as_str())
                != Some("user")
        {
            contents.insert(
                0,
                json!({"role": "user", "parts": [{"text": "Continue."}]}),
            );
        }
        body.insert("contents".into(), Value::Array(contents));

        if route.capabilities.tool_calls && !req.prefix_stable_tools.is_empty() {
            let decls: Vec<Value> = req
                .prefix_stable_tools
                .iter()
                .map(|t| {
                    let mut params = t.parameters.clone();
                    sanitize_gemini_schema(&mut params);
                    let mut decl = serde_json::Map::new();
                    decl.insert("name".into(), Value::String(t.name.clone()));
                    decl.insert("description".into(), Value::String(t.description.clone()));
                    // Gemini rejects `parameters` with `type: "object"` and empty `properties`;
                    // omit `parameters` entirely for parameterless functions per Gemini spec.
                    if has_non_empty_object_properties(&params) {
                        decl.insert("parameters".into(), params);
                    }
                    Value::Object(decl)
                })
                .collect();
            body.insert(
                "tools".into(),
                json!([{ "functionDeclarations": decls }]),
            );
            if let Some(choice) = &params.tool_choice {
                let fn_cfg = match choice {
                    nola_types::ToolChoice::Auto => json!({ "mode": "AUTO" }),
                    nola_types::ToolChoice::Disabled => json!({ "mode": "NONE" }),
                    nola_types::ToolChoice::Required => json!({ "mode": "ANY" }),
                    nola_types::ToolChoice::Named(name) => json!({
                        "mode": "ANY",
                        "allowedFunctionNames": [name]
                    }),
                };
                body.insert("toolConfig".into(), json!({ "functionCallingConfig": fn_cfg }));
            }
        }

        let mut gen_cfg = serde_json::Map::new();
        gen_cfg.insert("maxOutputTokens".into(), json!(req.max_output_tokens));
        if crate::adapter::allows_sampling(route) {
            if let Some(t) = route.temperature {
                gen_cfg.insert("temperature".into(), json!(t));
            }
            if let Some(tp) = route.top_p {
                gen_cfg.insert("topP".into(), json!(tp));
            }
            if let Some(tk) = params.top_k.or(route.top_k) {
                gen_cfg.insert("topK".into(), json!(tk));
            }
            if let Some(seed) = params.seed {
                gen_cfg.insert("seed".into(), json!(seed));
            }
        }
        if !params.stop.is_empty() {
            gen_cfg.insert("stopSequences".into(), json!(params.stop));
        }
        if route.capabilities.reasoning {
            match gemini_thinking_family(&route.model) {
                GeminiThinkingFamily::None => {}
                GeminiThinkingFamily::Budget { min_budget } => {
                    if let Some(budget) = params.thinking_budget {
                        let effective = if budget == 0 { min_budget } else { budget.max(min_budget) };
                        gen_cfg.insert(
                            "thinkingConfig".into(),
                            json!({ "thinkingBudget": effective, "includeThoughts": effective > 0 }),
                        );
                    } else if let Some(effort) =
                        normalized_wire_reasoning_effort(route.reasoning_effort.as_deref())
                    {
                        let effort_lower = effort.to_ascii_lowercase();
                        if let Some(budget) = effort_lower
                            .strip_prefix("budget:")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                        {
                            let effective = if budget == 0 { min_budget } else { budget.max(min_budget) };
                            gen_cfg.insert(
                                "thinkingConfig".into(),
                                json!({ "thinkingBudget": effective, "includeThoughts": effective > 0 }),
                            );
                        } else {
                            let (budget, include_thoughts) = match effort_lower.as_str() {
                                "none" => (min_budget, false),
                                "minimal" => (512usize.max(min_budget), true),
                                "low" => (2048usize.max(min_budget), true),
                                "medium" => (8192usize.max(min_budget), true),
                                "high" | "xhigh" | "max" | "ultra" => (24576usize.max(min_budget), true),
                                _ => (0, false),
                            };
                            if budget > 0 || effort_lower == "none" {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingBudget": budget, "includeThoughts": include_thoughts }),
                                );
                            }
                        }
                    }
                }
                GeminiThinkingFamily::Level {
                    supports_minimal,
                    supports_medium,
                } => {
                    if let Some(effort) =
                        normalized_wire_reasoning_effort(route.reasoning_effort.as_deref())
                    {
                        let effort_lower = effort.to_ascii_lowercase();
                        let minimal_level = if supports_minimal { "MINIMAL" } else { "LOW" };
                        let medium_level = if supports_medium { "MEDIUM" } else { "HIGH" };
                        match effort_lower.as_str() {
                            "none" => {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingLevel": minimal_level, "includeThoughts": false }),
                                );
                            }
                            "minimal" => {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingLevel": minimal_level, "includeThoughts": true }),
                                );
                            }
                            "low" => {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingLevel": "LOW", "includeThoughts": true }),
                                );
                            }
                            "medium" => {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingLevel": medium_level, "includeThoughts": true }),
                                );
                            }
                            "high" | "xhigh" | "max" | "ultra" => {
                                gen_cfg.insert(
                                    "thinkingConfig".into(),
                                    json!({ "thinkingLevel": "HIGH", "includeThoughts": true }),
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if let Some(schema) = &req.json_schema {
            let mut sanitized = schema.clone();
            sanitize_gemini_schema(&mut sanitized);
            gen_cfg.insert("responseMimeType".into(), json!("application/json"));
            gen_cfg.insert("responseSchema".into(), sanitized);
        }
        body.insert("generationConfig".into(), Value::Object(gen_cfg));

        let key = route.api_key.trim();
        let headers = json_headers(
            &[],
            (!key.is_empty()).then(|| ("x-goog-api-key", key.to_string())),
        );

        Ok(BuiltHttpRequest {
            url: gemini_endpoint(&route.endpoint, &route.model, stream),
            headers,
            body: Value::Object(body),
        })
    }

    fn decode_response(
        &self,
        route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let response_id = owned_str(body, "responseId");
        let response_model = owned_str(body, "modelVersion").or_else(|| Some(route.model.clone()));
        let usage = parse_gemini_usage(body.get("usageMetadata"));

        let Some(candidate) = body
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
        else {
            if body
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
                .is_some_and(|r| !r.trim().is_empty())
            {
                return Ok(finalize_response(
                    response_id,
                    response_model,
                    String::new(),
                    None,
                    Vec::new(),
                    ModelStopReason::ContentFilter,
                    usage,
                    None,
                ));
            }
            return Err(LlmError::Wire(
                "gemini response missing candidates[0]".into(),
            ));
        };

        let stop_reason = str_field(candidate, "finishReason")
            .map(map_gemini_finish_reason)
            .unwrap_or(ModelStopReason::Stop);

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut cont_parts = Vec::new();
        let allow_tools = allows_tool_calls(stop_reason);
        if let Some(parts) = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for (idx, part) in parts.iter().enumerate() {
                cont_parts.push(part.clone());
                if let Some(text) = str_field(part, "text") {
                    if part.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                        reasoning.push_str(text);
                    } else {
                        content.push_str(text);
                    }
                } else if let Some(fc) = part.get("functionCall").filter(|_| allow_tools) {
                    if let Some(tc) = parse_gemini_function_call(fc, idx) {
                        tool_calls.push(tc);
                    }
                }
            }
        }

        let continuation = build_continuation(
            ModelProtocol::Gemini,
            &route.model,
            response_id.as_deref(),
            cont_parts,
            stop_reason,
        );
        Ok(finalize_response(
            response_id,
            response_model,
            content,
            non_empty_string(reasoning),
            tool_calls,
            stop_reason,
            usage,
            continuation,
        ))
    }

    fn parse_sse_stream_cancellable(
        &self,
        route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        cancel: Option<Arc<AtomicBool>>,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut acc = SseResponseAccumulator::new();
        let mut tool_calls = Vec::new();
        let mut cont_parts = Vec::new();
        let mut saw_any_chunk = false;

        for_each_sse_frame(reader, cancel, |frame| {
            let SseFrame::Json { payload: chunk, .. } = frame else {
                return Ok(());
            };
            saw_any_chunk = true;
            if let Some(err) = chunk.get("error").filter(|v| !v.is_null()) {
                let code_num = err.get("code").and_then(Value::as_u64).and_then(|n| u16::try_from(n).ok());
                let status_str = err.get("status").and_then(Value::as_str).unwrap_or("");
                let mapped_status = code_num.filter(|s| matches!(*s, 408 | 429 | 500 | 502 | 503 | 504 | 529))
                    .or_else(|| match status_str {
                        "RESOURCE_EXHAUSTED" => Some(429),
                        "INTERNAL" => Some(500),
                        "UNAVAILABLE" => Some(503),
                        "DEADLINE_EXCEEDED" => Some(504),
                        _ => None,
                    });
                if let Some(status) = mapped_status {
                    return Err(LlmError::Status { status, body: err.to_string() });
                }
                return Err(LlmError::Wire(format!("gemini SSE error: {err}")));
            }
            acc.set_id_if_none(str_field(&chunk, "responseId"));
            acc.set_model_if_none(str_field(&chunk, "modelVersion"));
            if let Some(u) = chunk.get("usageMetadata").filter(|v| v.is_object()) {
                acc.usage = parse_gemini_usage(Some(u));
            }
            let Some(cand) = chunk
                .get("candidates")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            else {
                if chunk
                    .pointer("/promptFeedback/blockReason")
                    .and_then(Value::as_str)
                    .is_some_and(|r| !r.trim().is_empty())
                {
                    acc.stop_reason = ModelStopReason::ContentFilter;
                    acc.saw_terminal = true;
                }
                return Ok(());
            };
            if let Some(fr) = str_field(cand, "finishReason").filter(|s| !s.trim().is_empty()) {
                acc.stop_reason = map_gemini_finish_reason(fr);
                acc.saw_terminal = true;
            }
            if let Some(parts) = cand
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
            {
                for part in parts {
                    push_gemini_cont_part(&mut cont_parts, part);
                    if let Some(text) = str_field(part, "text") {
                        if part.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                            acc.push_reasoning(text, on_delta)?;
                        } else {
                            acc.push_text(text, on_delta)?;
                        }
                    } else if let Some(fc) = part
                        .get("functionCall")
                        .filter(|_| allows_tool_calls(acc.stop_reason))
                    {
                        if let Some(tc) = parse_gemini_function_call(fc, tool_calls.len()) {
                            let args_str = serde_json::to_string(&tc.arguments)
                                .unwrap_or_else(|_| "{}".into());
                            on_delta(ModelStreamDelta::ToolCallStart {
                                call_id: tc.call_id.clone(),
                                name: tc.name.clone(),
                            });
                            on_delta(ModelStreamDelta::ToolCallArgsDelta {
                                call_id: tc.call_id.clone(),
                                delta: args_str,
                            });
                            tool_calls.push(tc);
                        }
                    }
                }
            }
            Ok(())
        })?;

        if !saw_any_chunk {
            return Err(LlmError::Wire("gemini SSE stream ended empty".into()));
        }
        acc.require_terminal("gemini SSE stream ended prematurely without finishReason")?;
        if !allows_tool_calls(acc.stop_reason) {
            tool_calls.clear();
        }

        let continuation = build_continuation(
            ModelProtocol::Gemini,
            &route.model,
            acc.response_id.as_deref(),
            cont_parts,
            acc.stop_reason,
        );
        acc.set_model_if_none(Some(&route.model));
        acc.flush_text(on_delta)?;
        Ok(acc.finalize(tool_calls, continuation))
    }
}
