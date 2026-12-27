// SPDX-License-Identifier: AGPL-3.0-only
//! OpenAI Responses wire adapter (`responses`).
//! Shared by `SiwcResponsesAdapter` with clean continuation replay and strict media limits.

use std::collections::HashMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, HistoryMessage, MediaAttachment, ModelProtocol, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse,
    StructuredModelRequest,
};
use serde_json::{json, Value};

use crate::adapter::{
    finalize_response, format_tail_reminders, join_frozen_system_prefix,
    normalized_wire_reasoning_effort, parse_tool_arguments, BuiltHttpRequest, LlmError,
    ProtocolMediaLimits, ProviderWireAdapter,
};
use crate::openai_chat::parse_openai_usage;
use crate::streaming::{
    allows_tool_calls, bearer_headers, build_continuation, finalize_partial_tool_calls,
    for_each_sse_frame, non_empty_string, normalized_media_mime, owned_str, resolve_v1_endpoint,
    str_field, validate_request_media, SseFrame, SseResponseAccumulator,
};

pub struct OpenAiResponsesAdapter;

fn map_responses_incomplete_reason(obj: &Value, status: &str) -> Option<ModelStopReason> {
    let reason = obj
        .get("incomplete_details")
        .and_then(|d| str_field(d, "reason"))
        .unwrap_or("");
    if reason == "content_filter" {
        Some(ModelStopReason::ContentFilter)
    } else if status == "incomplete" {
        Some(ModelStopReason::OutputLimit)
    } else {
        None
    }
}

fn responses_media_parts(text: &str, media: &[MediaAttachment]) -> Vec<Value> {
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(json!({"type": "input_text", "text": text}));
    }
    for att in media {
        let mime = normalized_media_mime(&att.mime_type);
        let data_url = format!("data:{mime};base64,{}", att.bytes_base64);
        if mime == "application/pdf" {
            parts.push(json!({
                "type": "input_file",
                "filename": att.filename,
                "file_data": data_url
            }));
        } else {
            parts.push(json!({
                "type": "input_image",
                "image_url": data_url
            }));
        }
    }
    parts
}

pub(crate) fn build_responses_body(
    protocol: ModelProtocol,
    route: &ModelRouteConfig,
    req: &StructuredModelRequest,
    params: &GenerationParams,
    stream: bool,
    force_store_false: bool,
) -> Result<Value, LlmError> {
    validate_request_media(ProtocolMediaLimits::OPENAI, req, &route.capabilities)?;

    let _ = params;
    let mut input: Vec<Value> = Vec::new();
    let mut buffered_tool_media: Vec<MediaAttachment> = Vec::new();
    for msg in &req.history {
        if !matches!(msg, HistoryMessage::Tool { .. }) && !buffered_tool_media.is_empty() {
            input.push(json!({
                "type": "message",
                "role": "user",
                "content": responses_media_parts("Attached media from tool outputs:", &buffered_tool_media)
            }));
            buffered_tool_media.clear();
        }
        match msg {
            HistoryMessage::User { content, media } => {
                if media.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": [{"type": "input_text", "text": content}]
                    }));
                } else {
                    input.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": responses_media_parts(content, media)
                    }));
                }
            }
            HistoryMessage::Assistant {
                content,
                tool_calls,
                continuation,
                ..
            } => {
                if let Some(cont) = continuation.as_ref().filter(|c| {
                    c.protocol == protocol && c.model == route.model && !c.items.is_empty()
                }) {
                    // Previously compacted sessions may still have server-bound message
                    // or function IDs after their associated reasoning items were pruned.
                    let has_reasoning = cont.items.iter().any(|item| item["type"] == "reasoning");
                    for item in &cont.items {
                        if force_store_false || !has_reasoning {
                            let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            // Under store:false, drop reasoning items lacking encrypted_content and strip unstored server IDs
                            if force_store_false && item_type == "reasoning" && item["encrypted_content"].as_str().is_none_or(str::is_empty) {
                                continue;
                            }
                            let mut cleaned = item.clone();
                            if let Some(obj) = cleaned.as_object_mut() {
                                if item_type == "message" || item_type == "function_call" {
                                    obj.remove("id");
                                    obj.remove("status");
                                }
                            }
                            input.push(cleaned);
                        } else {
                            input.push(item.clone());
                        }
                    }
                } else {
                    if !content.is_empty() {
                        input.push(json!({
                            "type": "message",
                            "role": "assistant",
                            "content": [{"type": "output_text", "text": content}]
                        }));
                    }
                    for tc in tool_calls {
                        let mut fc = serde_json::Map::new();
                        fc.insert("type".into(), Value::String("function_call".into()));
                        fc.insert("call_id".into(), Value::String(tc.call_id.clone()));
                        fc.insert("name".into(), Value::String(tc.name.clone()));
                        if protocol == ModelProtocol::SiwcResponses {
                            fc.insert("namespace".into(), Value::String("nola".into()));
                        }
                        fc.insert(
                            "arguments".into(),
                            Value::String(
                                serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into()),
                            ),
                        );
                        input.push(Value::Object(fc));
                    }
                }
            }
            HistoryMessage::Tool {
                call_id,
                payload,
                media,
                ..
            } => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": payload.to_model_string()
                }));
                buffered_tool_media.extend(media.iter().cloned());
            }
        }
    }
    if !buffered_tool_media.is_empty() {
        input.push(json!({
            "type": "message",
            "role": "user",
            "content": responses_media_parts("Attached media from tool outputs:", &buffered_tool_media)
        }));
    }

    if let Some(tail) = format_tail_reminders(&req.ephemeral_tail_reminders) {
        input.push(json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": tail}]
        }));
    }

    let mut body = serde_json::Map::new();
    body.insert("model".into(), Value::String(route.model.clone()));
    let instructions = join_frozen_system_prefix(req);
    if !instructions.is_empty() {
        body.insert("instructions".into(), Value::String(instructions));
    }
    body.insert("input".into(), Value::Array(input));
    body.insert("max_output_tokens".into(), json!(req.max_output_tokens));
    body.insert("stream".into(), Value::Bool(stream));
    let official_openai = url::Url::parse(&route.endpoint)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case("api.openai.com")))
        .unwrap_or(false);
    if force_store_false {
        body.insert("store".into(), Value::Bool(false));
    }
    if route.capabilities.reasoning && (force_store_false || !official_openai) {
        body.insert(
            "include".into(),
            json!(["reasoning.encrypted_content"]),
        );
    }
    if crate::adapter::allows_sampling(route) {
        if let Some(t) = route.temperature {
            body.insert("temperature".into(), json!(t));
        }
        if let Some(tp) = route.top_p {
            body.insert("top_p".into(), json!(tp));
        }
    }
    if let Some(raw_effort) = normalized_wire_reasoning_effort(route.reasoning_effort.as_deref()) {
        if route.capabilities.reasoning {
            let wire_effort = match raw_effort.to_ascii_lowercase().as_str() {
                "none" => Some("none"),
                "minimal" => Some("minimal"),
                "low" => Some("low"),
                "medium" => Some("medium"),
                "high" => Some("high"),
                "xhigh" | "max" | "ultra" => Some("xhigh"),
                _ => None,
            };
            if let Some(effort) = wire_effort {
                let mut r_obj = serde_json::Map::new();
                r_obj.insert("effort".into(), Value::String(effort.to_string()));
                if route.capabilities.supports_reasoning_summary && effort != "none" {
                    r_obj.insert("summary".into(), Value::String("auto".into()));
                }
                body.insert("reasoning".into(), Value::Object(r_obj));
            }
        }
    }
    if official_openai {
        if let Some(cache_key) = route.prompt_cache_key.as_deref().filter(|s| !s.is_empty()) {
            body.insert("prompt_cache_key".into(), Value::String(cache_key.to_string()));
        }
    }
    if route.capabilities.tool_calls && !req.prefix_stable_tools.is_empty() {
        let tools: Vec<Value> = req
            .prefix_stable_tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    // Keep optional parameters optional across providers. In particular,
                    // tools with several actions have parameters specific to each action.
                    "strict": false,
                    "parameters": crate::streaming::sanitize_tool_parameters(&t.parameters),
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
        crate::adapter::apply_tool_choice(&mut body, params, route.protocol);
    }
    if let Some(schema) = &req.json_schema {
        body.insert(
            "text".into(),
            json!({
                "format": {
                    "type": "json_schema",
                    "name": "nola_structured_output",
                    "strict": true,
                    "schema": schema
                }
            }),
        );
    }

    Ok(Value::Object(body))
}

pub(crate) fn decode_responses_body(
    protocol: ModelProtocol,
    route: &ModelRouteConfig,
    body: &Value,
) -> Result<NormalizedModelResponse, LlmError> {
    decode_responses_body_with_default_stop(protocol, route, body, ModelStopReason::Stop)
}

fn decode_responses_body_with_default_stop(
    protocol: ModelProtocol,
    route: &ModelRouteConfig,
    body: &Value,
    default_stop_reason: ModelStopReason,
) -> Result<NormalizedModelResponse, LlmError> {
    let response_id = owned_str(body, "id");
    let response_model = owned_str(body, "model");
    let status = str_field(body, "status").unwrap_or("completed");
    if status == "failed" || status == "cancelled" {
        let err = body
            .get("error")
            .map(ToString::to_string)
            .unwrap_or_else(|| status.to_string());
        return Err(LlmError::Wire(format!("responses API {status}: {err}")));
    }
    let stop_reason =
        map_responses_incomplete_reason(body, status).unwrap_or(default_stop_reason);

    let output = body
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    let mut cont_items = Vec::new();
    let allow_tools = allows_tool_calls(stop_reason);

    for item in &output {
        cont_items.push(item.clone());
        match str_field(item, "type").unwrap_or("") {
            "message" => {
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    for p in parts {
                        if let Some(t) = str_field(p, "text") {
                            content.push_str(t);
                        }
                    }
                }
            }
            "reasoning" => {
                let before_len = reasoning.len();
                for key in ["summary", "content"] {
                    if let Some(parts) = item.get(key).and_then(Value::as_array) {
                        for p in parts {
                            if let Some(t) = str_field(p, "text") {
                                reasoning.push_str(t);
                            }
                        }
                    }
                    if reasoning.len() > before_len {
                        break;
                    }
                }
            }
            "function_call" if allow_tools => {
                let call_id = str_field(item, "call_id")
                    .or_else(|| str_field(item, "id"))
                    .unwrap_or("call_0")
                    .to_string();
                let name = str_field(item, "name").unwrap_or("").to_string();
                let raw_args = str_field(item, "arguments").unwrap_or("{}");
                if !name.is_empty() {
                    tool_calls.push(ModelToolCall {
                        call_id,
                        name,
                        arguments: parse_tool_arguments(raw_args)?,
                    });
                }
            }
            _ => {}
        }
    }

    let continuation = build_continuation(
        protocol,
        &route.model,
        response_id.as_deref(),
        cont_items,
        stop_reason,
    );
    Ok(finalize_response(
        response_id,
        response_model,
        content,
        non_empty_string(reasoning),
        tool_calls,
        stop_reason,
        parse_openai_usage(body.get("usage")),
        continuation,
    ))
}

pub(crate) fn parse_responses_sse(
    protocol: ModelProtocol,
    route: &ModelRouteConfig,
    reader: &mut dyn BufRead,
    cancel: Option<Arc<AtomicBool>>,
    on_delta: &mut dyn FnMut(ModelStreamDelta),
) -> Result<NormalizedModelResponse, LlmError> {
    let mut acc = SseResponseAccumulator::new();
    let mut final_response_obj: Option<Value> = None;
    let mut calls: Vec<(String, String, String)> = Vec::new();
    let mut call_index: HashMap<String, usize> = HashMap::new();
    let mut item_id_to_call_id: HashMap<String, String> = HashMap::new();

    for_each_sse_frame(reader, cancel, |frame| {
        let (event, payload) = match frame {
            SseFrame::Done => {
                acc.saw_terminal = true;
                return Ok(());
            }
            SseFrame::Json { event, payload } => (event, payload),
        };
        let kind = str_field(&payload, "type")
            .or(event.as_deref())
            .unwrap_or("");
        match kind {
            "error" | "response.failed" => {
                let err_obj = payload
                    .get("error")
                    .or_else(|| payload.get("response").and_then(|r| r.get("error")))
                    .unwrap_or(&payload);
                let err_code = str_field(err_obj, "code")
                    .or_else(|| str_field(err_obj, "type"))
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let transient_status = match err_code.as_str() {
                    "rate_limit_exceeded" | "rate_limit_error" => Some(429),
                    "server_error" | "overloaded_error" | "service_unavailable"
                    | "api_connection_error" | "internal_error" => Some(503),
                    "timeout" | "request_timeout" => Some(504),
                    _ => err_obj
                        .get("status")
                        .and_then(Value::as_u64)
                        .and_then(|s| u16::try_from(s).ok())
                        .filter(|s| matches!(*s, 408 | 429 | 500 | 502 | 503 | 504 | 529)),
                };
                if let Some(status) = transient_status {
                    return Err(LlmError::Status {
                        status,
                        body: format!("responses SSE error ({kind}): {payload}"),
                    });
                }
                return Err(LlmError::Wire(format!("responses SSE error ({kind}): {payload}")));
            }
            "response.output_text.delta" => {
                if let Some(d) = str_field(&payload, "delta") {
                    acc.push_text(d, on_delta)?;
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(d) = str_field(&payload, "delta") {
                    acc.push_reasoning(d, on_delta)?;
                }
            }
            "response.output_item.added" => {
                if let Some(item) = payload
                    .get("item")
                    .filter(|i| str_field(i, "type") == Some("function_call"))
                {
                    let cid = str_field(item, "call_id")
                        .or_else(|| str_field(item, "id"))
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("call_{}", calls.len()));
                    if let Some(item_id) = str_field(item, "id") {
                        item_id_to_call_id.insert(item_id.to_string(), cid.clone());
                    }
                    let name = str_field(item, "name").unwrap_or("").to_string();
                    if let Some(&idx) = call_index.get(&cid) {
                        calls[idx].1 = name.clone();
                    } else {
                        call_index.insert(cid.clone(), calls.len());
                        calls.push((cid.clone(), name.clone(), String::new()));
                    }
                    on_delta(ModelStreamDelta::ToolCallStart { call_id: cid, name });
                }
            }
            "response.function_call_arguments.delta" => {
                let raw_id = str_field(&payload, "call_id")
                    .or_else(|| str_field(&payload, "item_id"))
                    .filter(|s| !s.is_empty());
                let cid = match raw_id {
                    Some(raw) => item_id_to_call_id
                        .get(raw)
                        .cloned()
                        .unwrap_or_else(|| raw.to_string()),
                    None => calls
                        .last()
                        .map(|(id, _, _)| id.clone())
                        .unwrap_or_else(|| format!("call_{}", calls.len())),
                };
                if let Some(d) = str_field(&payload, "delta") {
                    let idx = *call_index.entry(cid.clone()).or_insert_with(|| {
                        let idx = calls.len();
                        calls.push((cid.clone(), String::new(), String::new()));
                        idx
                    });
                    calls[idx].2.push_str(d);
                    on_delta(ModelStreamDelta::ToolCallArgsDelta {
                        call_id: cid,
                        delta: d.to_string(),
                    });
                }
            }
            "response.completed" | "response.incomplete" => {
                acc.saw_terminal = true;
                if kind == "response.incomplete" {
                    acc.stop_reason = ModelStopReason::OutputLimit;
                }
                if let Some(resp) = payload.get("response") {
                    acc.usage = parse_openai_usage(resp.get("usage"));
                    final_response_obj = Some(resp.clone());
                }
            }
            _ => {}
        }
        Ok(())
    })?;

    acc.flush_text(on_delta)?;

    if let Some(resp) = final_response_obj {
        let status = str_field(&resp, "status").unwrap_or("completed");
        let has_output = resp
            .get("output")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if has_output || status == "failed" || status == "cancelled" {
            let mut decoded =
                decode_responses_body_with_default_stop(protocol, route, &resp, acc.stop_reason)?;
            if decoded.content.is_empty() && !acc.content.is_empty() {
                decoded.content = acc.content;
            }
            if decoded.reasoning.as_deref().is_none_or(str::is_empty) && !acc.reasoning.is_empty() {
                decoded.reasoning = Some(acc.reasoning);
            }
            return Ok(decoded);
        }
        acc.response_id = owned_str(&resp, "id");
        acc.response_model = owned_str(&resp, "model");
        if let Some(sr) = map_responses_incomplete_reason(&resp, status) {
            acc.stop_reason = sr;
        }
    }
    acc.require_terminal("responses SSE stream ended prematurely without completion event")?;

    let tool_calls = finalize_partial_tool_calls(acc.stop_reason, calls)?;
    acc.set_model_if_none(Some(&route.model));
    Ok(acc.finalize(tool_calls, None))
}

impl ProviderWireAdapter for OpenAiResponsesAdapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::OpenAiResponses
    }

    fn media_limits(&self) -> ProtocolMediaLimits {
        ProtocolMediaLimits::OPENAI
    }

    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        let plan = route.connection_id.starts_with("chatgpt-plan:");
        if plan && route.endpoint != "https://api.openai.com/v1" {
            return Err(LlmError::Wire("Invalid ChatGPT plan endpoint".into()));
        }
        let body = build_responses_body(
            ModelProtocol::OpenAiResponses,
            route,
            req,
            params,
            stream || plan,
            plan,
        )?;
        Ok(BuiltHttpRequest {
            url: resolve_v1_endpoint(&route.endpoint, "/responses"),
            headers: bearer_headers(&route.api_key),
            body,
        })
    }

    fn decode_response(
        &self,
        route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError> {
        decode_responses_body(ModelProtocol::OpenAiResponses, route, body)
    }

    fn parse_sse_stream_cancellable(
        &self,
        route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        cancel: Option<Arc<AtomicBool>>,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        parse_responses_sse(ModelProtocol::OpenAiResponses, route, reader, cancel, on_delta)
    }
}
