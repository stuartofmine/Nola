// SPDX-License-Identifier: AGPL-3.0-only
//! SIWC Responses wire adapter (`siwc_responses`).
//! Uses the official `https://api.openai.com/v1/responses` under Nola's own name, enforces `stream: true` and `store: false`,
//! strips forbidden sampling/token fields, strips internal `x-nola-read-only` schema extensions,
//! and wraps local function tools inside the top-level `nola` namespace.

use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, ModelProtocol, ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse,
    StructuredModelRequest,
};
use serde_json::{json, Value};

use crate::adapter::{BuiltHttpRequest, LlmError, ProtocolMediaLimits, ProviderWireAdapter};
use crate::openai_responses::{build_responses_body, decode_responses_body, parse_responses_sse};
use crate::streaming::{bearer_headers, resolve_v1_endpoint, str_field, strip_json_keys};

pub struct SiwcResponsesAdapter;

const OFFICIAL_SIWC_RESPONSES_URL: &str = "https://api.openai.com/v1/responses";

fn siwc_endpoint(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("https://api.openai.com")
        || trimmed.eq_ignore_ascii_case("https://api.openai.com/v1")
    {
        return OFFICIAL_SIWC_RESPONSES_URL.to_string();
    }
    resolve_v1_endpoint(trimmed, "/responses")
}

fn strip_siwc_namespace(name: &str) -> String {
    name.strip_prefix("nola.")
        .or_else(|| name.strip_prefix("nola/"))
        .or_else(|| name.strip_prefix("nola:"))
        .unwrap_or(name)
        .to_string()
}

/// Apply SIWC-specific wire constraints on top of the canonical Responses payload:
/// - Enforce `stream: true` and `store: false`.
/// - Strip forbidden fields (`max_output_tokens`, `temperature`, `top_p`, `seed`, `stop`).
/// - Strip internal `x-nola-read-only` extension fields and wrap function tools in the `nola` namespace.
fn apply_siwc_payload_contract(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    obj.insert("stream".into(), Value::Bool(true));
    obj.insert("store".into(), Value::Bool(false));
    obj.remove("max_output_tokens");
    obj.remove("temperature");
    obj.remove("top_p");
    obj.remove("seed");
    obj.remove("stop");

    if let Some(Value::Array(raw_tools)) = obj.remove("tools") {
        let mut fn_tools = Vec::new();
        let mut other_tools = Vec::new();
        for mut tool in raw_tools {
            strip_json_keys(&mut tool, &["x-nola-read-only"]);
            if str_field(&tool, "type") == Some("function") {
                if let Some(tobj) = tool.as_object_mut() {
                    tobj.entry("strict").or_insert(Value::Bool(false));
                }
                fn_tools.push(tool);
            } else {
                other_tools.push(tool);
            }
        }
        let mut wrapped = other_tools;
        if !fn_tools.is_empty() {
            wrapped.push(json!({
                "type": "namespace",
                "name": "nola",
                "description": "Nola workspace tools",
                "tools": fn_tools
            }));
        }
        if !wrapped.is_empty() {
            obj.insert("tools".into(), Value::Array(wrapped));
        }
    }
}

impl ProviderWireAdapter for SiwcResponsesAdapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::SiwcResponses
    }

    fn media_limits(&self) -> ProtocolMediaLimits {
        ProtocolMediaLimits::OPENAI
    }

    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        _stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        let mut body = build_responses_body(
            ModelProtocol::SiwcResponses,
            route,
            req,
            params,
            true,
            true,
        )?;
        apply_siwc_payload_contract(&mut body);
        let url = siwc_endpoint(&route.endpoint);
        let mut headers = bearer_headers(&route.api_key);
        headers.insert("User-Agent".into(), "Nola/2.0".into());
        // A session of Nola 0.1.9 and before, until the person signs in again.
        if url.contains("chatgpt.com/backend-api/codex") {
            headers.insert("originator".into(), "nola".into());
            if let Some(cache_key) = route.prompt_cache_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                headers.insert("session_id".into(), cache_key.to_string());
            }
        }
        Ok(BuiltHttpRequest {
            url,
            headers,
            body,
        })
    }

    fn decode_response(
        &self,
        route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut resp = decode_responses_body(ModelProtocol::SiwcResponses, route, body)?;
        for tc in &mut resp.tool_calls {
            tc.name = strip_siwc_namespace(&tc.name);
        }
        Ok(resp)
    }

    fn parse_sse_stream_cancellable(
        &self,
        route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        cancel: Option<Arc<AtomicBool>>,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut wrapped_delta = |delta: ModelStreamDelta| {
            let normalized = match delta {
                ModelStreamDelta::ToolCallStart { call_id, name } => {
                    ModelStreamDelta::ToolCallStart {
                        call_id,
                        name: strip_siwc_namespace(&name),
                    }
                }
                other => other,
            };
            on_delta(normalized);
        };
        let mut resp = parse_responses_sse(
            ModelProtocol::SiwcResponses,
            route,
            reader,
            cancel,
            &mut wrapped_delta,
        )?;
        for tc in &mut resp.tool_calls {
            tc.name = strip_siwc_namespace(&tc.name);
        }
        Ok(resp)
    }
}
