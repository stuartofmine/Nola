// SPDX-License-Identifier: Apache-2.0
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
    "default",
    "x-nola-read-only",
];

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
    let clean_model = model.trim().trim_start_matches("models/");
    if root.ends_with("/v1beta/models") || root.ends_with("/v1/models") {
        format!("{root}/{clean_model}:{action}")
    } else if root.ends_with("/v1beta") || root.ends_with("/v1") {
        format!("{root}/models/{clean_model}:{action}")
    } else {
        format!("{root}/v1beta/models/{clean_model}:{action}")
    }
}

fn sanitize_gemini_schema(val: &mut Value) {
    strip_json_keys(val, GEMINI_STRIPPED_SCHEMA_KEYS);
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
                    let parts = if let Some(cont) = continuation.as_ref().filter(|c| {
                        c.protocol == ModelProtocol::Gemini
                            && c.model == route.model
                            && !c.items.is_empty()
                    }) {
                        cont.items.clone()
                    } else {
                        let mut p = Vec::new();
                        if !content.is_empty() {
                            p.push(json!({"text": content}));
                        }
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
                            p.push(json!({ "functionCall": Value::Object(fc) }));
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
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": params
                    })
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
            let model_lower = route.model.trim().to_ascii_lowercase();
            let is_gemini_25 = model_lower.contains("gemini-2.5") || model_lower.contains("gemini-2.0");
            let is_gemini_25_pro = model_lower.contains("gemini-2.5-pro");
            if let Some(budget) = params.thinking_budget {
                let effective = if is_gemini_25_pro && budget == 0 { 128 } else { budget };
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
                    let effective = if is_gemini_25_pro && budget == 0 { 128 } else { budget };
                    gen_cfg.insert(
                        "thinkingConfig".into(),
                        json!({ "thinkingBudget": effective, "includeThoughts": effective > 0 }),
                    );
                } else if is_gemini_25 {
                    let budget = match effort_lower.as_str() {
                        "none" => if is_gemini_25_pro { 128 } else { 0 },
                        "minimal" => 512,
                        "low" => 2048,
                        "medium" => 8192,
                        "high" | "xhigh" | "max" | "ultra" => 24576,
                        _ => 0,
                    };
                    if budget > 0 || effort_lower == "none" {
                        gen_cfg.insert(
                            "thinkingConfig".into(),
                            json!({ "thinkingBudget": budget, "includeThoughts": budget > 0 }),
                        );
                    }
                } else {
                    match effort_lower.as_str() {
                        "none" => {
                            gen_cfg.insert(
                                "thinkingConfig".into(),
                                json!({ "thinkingLevel": "MINIMAL", "includeThoughts": false }),
                            );
                        }
                        "minimal" => {
                            gen_cfg.insert(
                                "thinkingConfig".into(),
                                json!({ "thinkingLevel": "MINIMAL", "includeThoughts": true }),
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
                                json!({ "thinkingLevel": "MEDIUM", "includeThoughts": true }),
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
                            on_delta(ModelStreamDelta::ToolCallStart {
                                call_id: tc.call_id.clone(),
                                name: tc.name.clone(),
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
