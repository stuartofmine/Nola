// SPDX-License-Identifier: AGPL-3.0-only
//! Unified image generation & editing client for OpenAI-compatible (`/images/generations`,
//! `/images/edits`) and Google Gemini (`:predict` for Imagen, `:generateContent` for
//! native Gemini image models).

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nola_types::{ModelProtocol, ModelRouteConfig};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use url::Url;

use crate::adapter::LlmError;
use crate::client::{is_loopback_url, LlmClient};
use crate::privacy::is_local_or_lan_endpoint;
use crate::streaming::resolve_v1_endpoint;

const MAX_DOWNLOADED_IMAGE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_IMAGE_API_RESPONSE_BYTES: u64 = 128 * 1024 * 1024;

/// Reference image input for image-to-image editing.
#[derive(Debug, Clone)]
pub struct ReferenceImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub filename: String,
}

/// Request parameters for `LlmClient::generate_images`.
#[derive(Debug, Clone, Default)]
pub struct ImageGenRequest {
    pub prompt: String,
    pub reference_images: Vec<ReferenceImage>,
    pub size: Option<String>,
    pub quality: Option<String>,
    pub n: u8,
}

/// Single decoded image returned by an image generation endpoint.
#[derive(Debug, Clone)]
pub struct GeneratedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub revised_prompt: Option<String>,
}

/// Normalized image generation response across OpenAI and Gemini protocols.
#[derive(Debug, Clone, Default)]
pub struct ImageGenResponse {
    pub images: Vec<GeneratedImage>,
    pub text: Option<String>,
}

impl LlmClient {
    /// Generate or edit images using the configured model route.
    pub fn generate_images(
        &self,
        route: &ModelRouteConfig,
        req: &ImageGenRequest,
    ) -> Result<ImageGenResponse, LlmError> {
        self.generate_images_cancellable(route, req, None)
    }

    /// Generate or edit images with cooperative cancellation checks.
    pub fn generate_images_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &ImageGenRequest,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<ImageGenResponse, LlmError> {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(LlmError::Cancelled);
        }
        if req.prompt.trim().is_empty() {
            return Err(LlmError::Wire("image generation prompt must not be empty".into()));
        }
        if route.receives_only_chat_text() {
            return Err(LlmError::Wire(nola_types::data_tier::CHAT_TEXT_ONLY.into()));
        }
        let sanitized_req;
        let effective_req = if self.privacy_redaction {
            let mut copy = req.clone();
            copy.prompt = crate::privacy::PrivacyRedactor::redact_text_for_route(route, &copy.prompt);
            for img in &mut copy.reference_images {
                img.filename = crate::privacy::PrivacyRedactor::redact_text_for_route(route, &img.filename);
            }
            sanitized_req = copy;
            &sanitized_req
        } else {
            req
        };
        match route.protocol {
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses => {
                self.generate_images_openai(route, effective_req, cancel.as_ref())
            }
            ModelProtocol::Gemini => self.generate_images_gemini(route, effective_req, cancel.as_ref()),
            ModelProtocol::SiwcResponses
            | ModelProtocol::AnthropicMessages
            | ModelProtocol::AntigravityAcp => Err(LlmError::Wire(format!(
                "protocol '{}' does not support native image generation",
                route.protocol.as_str()
            ))),
        }
    }

    fn generate_images_openai(
        &self,
        route: &ModelRouteConfig,
        req: &ImageGenRequest,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<ImageGenResponse, LlmError> {
        let gpt_image = is_gpt_image_model(&route.model);
        let is_dalle3 = is_dalle3_model(&route.model);
        let is_dalle2 = is_dalle2_model(&route.model);
        if is_dalle3 && !req.reference_images.is_empty() {
            return Err(LlmError::Wire(
                "dall-e-3 does not support image editing with reference_images; use gpt-image-1, dall-e-2, or a Gemini image model instead".into(),
            ));
        }
        let count = if is_dalle3 { 1 } else { req.n.clamp(1, 4) };
        let normalized_size = req
            .size
            .as_deref()
            .and_then(|s| normalize_openai_size(s, &route.model));
        let raw_quality = req
            .quality
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let quality = if is_dalle2 {
            None
        } else if is_dalle3 {
            raw_quality.map(|q| {
                if q.eq_ignore_ascii_case("high") || q.eq_ignore_ascii_case("hd") {
                    "hd"
                } else {
                    "standard"
                }
            })
        } else {
            raw_quality
        };

        let (status, body_text) = if req.reference_images.is_empty() {
            let url = openai_image_endpoint(&route.endpoint, "/images/generations");
            let mut body = json!({
                "model": route.model,
                "prompt": req.prompt,
                "n": count,
            });
            if let Some(size) = normalized_size.as_deref() {
                body["size"] = json!(size);
            }
            if let Some(q) = quality {
                body["quality"] = json!(q);
            }
            if !gpt_image {
                body["response_format"] = json!("b64_json");
            }
            let headers = build_headers(route, Some(("authorization", bearer_value(&route.api_key))), "application/json")?;
            let bytes = serde_json::to_vec(&body)?;
            self.send_post(&url, headers, bytes, cancel)?
        } else {
            let url = openai_image_endpoint(&route.endpoint, "/images/edits");
            let (boundary, multipart_body) = build_openai_edits_multipart(
                route,
                req,
                count,
                normalized_size.as_deref(),
                quality,
                gpt_image,
            );
            let content_type = format!("multipart/form-data; boundary={boundary}");
            let headers = build_headers(route, Some(("authorization", bearer_value(&route.api_key))), &content_type)?;
            let (st, txt) = self.send_post(&url, headers, multipart_body, cancel)?;
            if matches!(st, 400 | 415) && txt.to_ascii_lowercase().contains("json") {
                // Clean JSON fallback for OpenAI-compatible gateways expecting JSON edits.
                let ref_urls: Vec<String> = req
                    .reference_images
                    .iter()
                    .map(|img| {
                        format!(
                            "data:{};base64,{}",
                            normalize_mime(&img.mime_type),
                            base64_encode(&img.bytes)
                        )
                    })
                    .collect();
                let mut body = json!({
                    "model": route.model,
                    "prompt": req.prompt,
                    "n": count,
                    "image": if ref_urls.len() == 1 { json!(ref_urls[0]) } else { json!(ref_urls) },
                });
                if let Some(size) = normalized_size.as_deref() {
                    body["size"] = json!(size);
                }
                if let Some(q) = quality {
                    body["quality"] = json!(q);
                }
                if !gpt_image {
                    body["response_format"] = json!("b64_json");
                }
                let json_headers = build_headers(route, Some(("authorization", bearer_value(&route.api_key))), "application/json")?;
                let bytes = serde_json::to_vec(&body)?;
                self.send_post(&url, json_headers, bytes, cancel)?
            } else {
                (st, txt)
            }
        };

        if !(200..300).contains(&status) {
            return Err(LlmError::Status {
                status,
                body: body_text,
            });
        }

        let payload: Value = serde_json::from_str(&body_text)
            .map_err(|e| LlmError::Wire(format!("invalid image generation JSON response: {e}")))?;
        let data = payload
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| LlmError::Wire("image generation response missing 'data' array".into()))?;

        let max_images = count as usize;
        let mut images = Vec::with_capacity(data.len().min(max_images));
        for item in data {
            if images.len() >= max_images {
                break;
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(LlmError::Cancelled);
            }
            let revised_prompt = item
                .get("revised_prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            if let Some(b64) = item.get("b64_json").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                let bytes = base64_decode(b64)
                    .map_err(|e| LlmError::Wire(format!("failed to decode b64_json image: {e}")))?;
                if bytes.is_empty() {
                    return Err(LlmError::Wire("decoded b64_json image payload is empty (0 bytes)".into()));
                }
                let mime_type = detect_image_mime(&bytes).to_string();
                images.push(GeneratedImage {
                    bytes,
                    mime_type,
                    revised_prompt,
                });
            } else if let Some(image_url) = item.get("url").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                let (bytes, header_mime) = self.fetch_generated_image_url(route, image_url, cancel)?;
                if bytes.is_empty() {
                    return Err(LlmError::Wire("downloaded image payload is empty (0 bytes)".into()));
                }
                let mime_type = header_mime
                    .filter(|m| m.starts_with("image/"))
                    .unwrap_or_else(|| detect_image_mime(&bytes).to_string());
                images.push(GeneratedImage {
                    bytes,
                    mime_type,
                    revised_prompt,
                });
            }
        }

        if images.is_empty() {
            return Err(LlmError::Wire(
                "image generation response contained no decodable images".into(),
            ));
        }

        Ok(ImageGenResponse { images, text: None })
    }

    fn generate_images_gemini(
        &self,
        route: &ModelRouteConfig,
        req: &ImageGenRequest,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<ImageGenResponse, LlmError> {
        let count = req.n.clamp(1, 4);
        let clean_model = route.model.trim().trim_start_matches("models/");
        let aspect_ratio = req.size.as_deref().and_then(size_to_aspect_ratio);
        let api_key_header = (!route.api_key.trim().is_empty())
            .then(|| ("x-goog-api-key", route.api_key.trim().to_string()));
        let headers = build_headers(route, api_key_header, "application/json")?;

        if clean_model.to_ascii_lowercase().starts_with("imagen") {
            if !req.reference_images.is_empty() {
                return Err(LlmError::Wire(
                    "Google Imagen ':predict' does not support image editing with reference_images; use a native Gemini image model (e.g. gemini-2.5-flash-image) or OpenAI gpt-image-1 instead".into(),
                ));
            }
            let url = gemini_action_endpoint(&route.endpoint, clean_model, "predict");
            let mut parameters = json!({
                "sampleCount": count,
            });
            if let Some(ar) = aspect_ratio.as_deref() {
                parameters["aspectRatio"] = json!(ar);
            }
            let body = json!({
                "instances": [{ "prompt": req.prompt }],
                "parameters": parameters,
            });
            let bytes = serde_json::to_vec(&body)?;
            let (status, body_text) = self.send_post(&url, headers, bytes, cancel)?;
            if !(200..300).contains(&status) {
                return Err(LlmError::Status {
                    status,
                    body: body_text,
                });
            }
            let payload: Value = serde_json::from_str(&body_text)
                .map_err(|e| LlmError::Wire(format!("invalid Imagen JSON response: {e}")))?;
            let predictions = payload
                .get("predictions")
                .and_then(Value::as_array)
                .ok_or_else(|| LlmError::Wire("Imagen response missing 'predictions' array".into()))?;
            let max_images = count as usize;
            let mut images = Vec::with_capacity(predictions.len().min(max_images));
            for pred in predictions {
                if images.len() >= max_images {
                    break;
                }
                let Some(b64) = pred
                    .get("bytesBase64Encoded")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let bytes = base64_decode(b64)
                    .map_err(|e| LlmError::Wire(format!("failed to decode Imagen base64: {e}")))?;
                if bytes.is_empty() {
                    return Err(LlmError::Wire("decoded Imagen image payload is empty (0 bytes)".into()));
                }
                let mime_type = pred
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .map(normalize_mime)
                    .filter(|s| s.starts_with("image/"))
                    .unwrap_or_else(|| detect_image_mime(&bytes).to_string());
                let revised_prompt = pred
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                images.push(GeneratedImage {
                    bytes,
                    mime_type,
                    revised_prompt,
                });
            }
            if images.is_empty() {
                return Err(LlmError::Wire(
                    "Imagen response contained no decodable images".into(),
                ));
            }
            return Ok(ImageGenResponse { images, text: None });
        }

        // Native Gemini image generation (`gemini-2.5-flash-image`, `gemini-3-pro-image-preview`, Nano Banana, etc.)
        let url = gemini_action_endpoint(&route.endpoint, clean_model, "generateContent");
        let mut parts = vec![json!({ "text": req.prompt })];
        for ref_img in &req.reference_images {
            parts.push(json!({
                "inlineData": {
                    "mimeType": normalize_mime(&ref_img.mime_type),
                    "data": base64_encode(&ref_img.bytes),
                }
            }));
        }
        let mut gen_config = json!({
            "responseModalities": ["TEXT", "IMAGE"],
        });
        if let Some(ar) = aspect_ratio.as_deref() {
            gen_config["imageConfig"] = json!({ "aspectRatio": ar });
        }
        if count > 1 {
            gen_config["candidateCount"] = json!(count);
        }
        let body = json!({
            "contents": [{
                "role": "user",
                "parts": parts,
            }],
            "generationConfig": gen_config,
        });
        let bytes = serde_json::to_vec(&body)?;
        let (status, body_text) = self.send_post(&url, headers, bytes, cancel)?;
        if !(200..300).contains(&status) {
            return Err(LlmError::Status {
                status,
                body: body_text,
            });
        }
        let payload: Value = serde_json::from_str(&body_text)
            .map_err(|e| LlmError::Wire(format!("invalid Gemini image JSON response: {e}")))?;

        let max_images = count as usize;
        let mut images = Vec::with_capacity(max_images);
        let mut texts = Vec::new();
        if let Some(candidates) = payload.get("candidates").and_then(Value::as_array) {
            'candidates: for cand in candidates {
                if images.len() >= max_images {
                    break;
                }
                let Some(resp_parts) = cand
                    .pointer("/content/parts")
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for part in resp_parts {
                    if let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data")) {
                        if images.len() >= max_images {
                            break 'candidates;
                        }
                        if let Some(b64) = inline
                            .get("data")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            let bytes = base64_decode(b64).map_err(|e| {
                                LlmError::Wire(format!("failed to decode Gemini inlineData: {e}"))
                            })?;
                            if bytes.is_empty() {
                                return Err(LlmError::Wire("decoded Gemini inlineData image payload is empty (0 bytes)".into()));
                            }
                            let mime_type = inline
                                .get("mimeType")
                                .or_else(|| inline.get("mime_type"))
                                .and_then(Value::as_str)
                                .map(normalize_mime)
                                .filter(|s| s.starts_with("image/"))
                                .unwrap_or_else(|| detect_image_mime(&bytes).to_string());
                            images.push(GeneratedImage {
                                bytes,
                                mime_type,
                                revised_prompt: None,
                            });
                            if images.len() >= max_images {
                                break 'candidates;
                            }
                        }
                    } else if let Some(txt) = part
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        texts.push(txt.to_string());
                    }
                }
            }
        }

        if images.is_empty() {
            let detail = if texts.is_empty() {
                "Gemini response contained no image parts".to_string()
            } else {
                format!("Gemini returned text without an image: {}", texts.join(" "))
            };
            return Err(LlmError::Wire(detail));
        }

        let text = (!texts.is_empty()).then(|| texts.join("\n"));
        Ok(ImageGenResponse { images, text })
    }

    fn send_post(
        &self,
        url: &str,
        headers: HeaderMap,
        body: Vec<u8>,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<(u16, String), LlmError> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(LlmError::Cancelled);
        }
        let client = self.client_for_url(url);
        let resp = client
            .post(url)
            .headers(headers)
            .body(body)
            .send()
            .map_err(|e| LlmError::Http(e.to_string()))?;
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(LlmError::Cancelled);
        }
        let status = resp.status().as_u16();
        let mut buf = Vec::new();
        resp.take(MAX_IMAGE_API_RESPONSE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| LlmError::Http(e.to_string()))?;
        if buf.len() as u64 > MAX_IMAGE_API_RESPONSE_BYTES {
            return Err(LlmError::Wire(format!(
                "image generation API response exceeds {} byte safety limit",
                MAX_IMAGE_API_RESPONSE_BYTES
            )));
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok((status, text))
    }

    fn fetch_generated_image_url(
        &self,
        route: &ModelRouteConfig,
        raw_url: &str,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<(Vec<u8>, Option<String>), LlmError> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(LlmError::Cancelled);
        }
        let parsed = Url::parse(raw_url)
            .map_err(|e| LlmError::Wire(format!("invalid image download URL: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(LlmError::Wire(format!(
                "refusing non-http(s) image URL scheme '{}'",
                parsed.scheme()
            )));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(LlmError::Wire("refusing image URL with embedded credentials".into()));
        }
        let allow_local = is_loopback_url(&route.endpoint) || is_local_or_lan_endpoint(&route.endpoint);
        let mut pinned_host_addrs: Option<(String, Vec<SocketAddr>)> = None;
        if !allow_local {
            if is_loopback_url(raw_url) || is_local_or_lan_endpoint(raw_url) {
                return Err(LlmError::Wire(
                    "refusing to fetch generated image from private or loopback address".into(),
                ));
            }
            let host = parsed
                .host_str()
                .ok_or_else(|| LlmError::Wire("image download URL missing host".into()))?;
            let clean_host = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = clean_host.parse::<IpAddr>() {
                if is_non_public_ip(ip) {
                    return Err(LlmError::Wire(
                        "refusing to fetch generated image from non-public IP".into(),
                    ));
                }
            } else {
                let port = parsed.port_or_known_default().unwrap_or(443);
                let addrs: Vec<SocketAddr> = (host, port)
                    .to_socket_addrs()
                    .map_err(|e| {
                        LlmError::Wire(format!(
                            "refusing to fetch generated image: DNS resolution failed for '{host}': {e}"
                        ))
                    })?
                    .collect();
                if addrs.is_empty() {
                    return Err(LlmError::Wire(format!(
                        "refusing to fetch generated image: DNS returned no addresses for '{host}'"
                    )));
                }
                for addr in &addrs {
                    if is_non_public_ip(addr.ip()) {
                        return Err(LlmError::Wire(
                            "refusing to fetch generated image resolving to non-public IP".into(),
                        ));
                    }
                }
                pinned_host_addrs = Some((host.to_string(), addrs));
            }
        }

        let resp = if let Some((host, addrs)) = pinned_host_addrs {
            let client = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(20))
                .timeout(Duration::from_secs(60))
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&host, &addrs)
                .build()
                .map_err(|e| LlmError::Http(format!("failed to build image download client: {e}")))?;
            client
                .get(raw_url)
                .send()
                .map_err(|e| LlmError::Http(format!("failed to download generated image: {e}")))?
        } else {
            let client = self.client_for_url(raw_url);
            client
                .get(raw_url)
                .send()
                .map_err(|e| LlmError::Http(format!("failed to download generated image: {e}")))?
        };
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(LlmError::Status {
                status,
                body: format!("image download returned HTTP {status}"),
            });
        }
        let header_mime = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut buf = Vec::new();
        resp.take(MAX_DOWNLOADED_IMAGE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| LlmError::Http(format!("failed reading generated image bytes: {e}")))?;
        if buf.len() as u64 > MAX_DOWNLOADED_IMAGE_BYTES {
            return Err(LlmError::Wire(format!(
                "generated image exceeds {} byte safety limit",
                MAX_DOWNLOADED_IMAGE_BYTES
            )));
        }
        if buf.is_empty() {
            return Err(LlmError::Wire(
                "downloaded image payload is empty (0 bytes)".into(),
            ));
        }
        Ok((buf, header_mime))
    }
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || oct[0] == 0
                || (oct[0] == 100 && (oct[1] & 0b1100_0000) == 64)
                || (oct[0] == 198 && (oct[1] == 18 || oct[1] == 19))
                || oct[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn bearer_value(api_key: &str) -> String {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("Bearer {trimmed}")
    }
}

fn build_headers(
    route: &ModelRouteConfig,
    auth: Option<(&str, String)>,
    content_type: &str,
) -> Result<HeaderMap, LlmError> {
    let mut map = HeaderMap::new();
    let ct = HeaderValue::from_str(content_type)
        .map_err(|e| LlmError::Http(format!("invalid content-type header: {e}")))?;
    map.insert(CONTENT_TYPE, ct);

    if let Some((k, v)) = auth {
        if !v.is_empty() {
            let name = if k.eq_ignore_ascii_case("authorization") {
                AUTHORIZATION
            } else {
                HeaderName::from_bytes(k.as_bytes())
                    .map_err(|e| LlmError::Http(format!("invalid header name '{k}': {e}")))?
            };
            let val = HeaderValue::from_str(&v)
                .map_err(|e| LlmError::Http(format!("invalid auth header value: {e}")))?;
            map.insert(name, val);
        }
    }

    for (k, v) in &route.headers {
        let key_lc = k.trim().to_ascii_lowercase();
        if key_lc.is_empty()
            || key_lc == "content-type"
            || key_lc == "authorization"
            || key_lc == "x-api-key"
            || key_lc == "x-goog-api-key"
            || k.contains('\r')
            || k.contains('\n')
            || v.contains('\r')
            || v.contains('\n')
        {
            continue;
        }
        let name = HeaderName::from_bytes(k.trim().as_bytes())
            .map_err(|e| LlmError::Http(format!("invalid header name '{k}': {e}")))?;
        let val = HeaderValue::from_str(v.trim())
            .map_err(|e| LlmError::Http(format!("invalid header value for '{k}': {e}")))?;
        map.entry(name).or_insert(val);
    }

    Ok(map)
}

fn is_gpt_image_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    base.starts_with("gpt-image")
}

fn is_dalle3_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().contains("dall-e-3")
}

fn is_dalle2_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().contains("dall-e-2")
}

fn openai_image_endpoint(base: &str, suffix: &str) -> String {
    let trimmed = base.trim();
    let (base_part, query_part) = trimmed.split_once('?').unwrap_or((trimmed, ""));
    let mut clean = base_part.trim_end_matches('/');
    for tail in ["/chat/completions", "/responses"] {
        if let Some(stripped) = clean.strip_suffix(tail) {
            clean = stripped.trim_end_matches('/');
            break;
        }
    }
    let resolved = resolve_v1_endpoint(clean, suffix);
    if query_part.is_empty() {
        resolved
    } else {
        format!("{resolved}?{query_part}")
    }
}

fn normalize_openai_size(raw: &str, model: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    let is_dalle3 = is_dalle3_model(model);
    let is_dalle2 = is_dalle2_model(model);
    match s.as_str() {
        "1:1" | "square" => Some("1024x1024".into()),
        "16:9" | "3:2" | "4:3" | "landscape" => Some(if is_dalle2 {
            "1024x1024".into()
        } else if is_dalle3 {
            "1792x1024".into()
        } else {
            "1536x1024".into()
        }),
        "9:16" | "2:3" | "3:4" | "portrait" => Some(if is_dalle2 {
            "1024x1024".into()
        } else if is_dalle3 {
            "1024x1792".into()
        } else {
            "1024x1536".into()
        }),
        _ => Some(s),
    }
}

fn size_to_aspect_ratio(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    match s.as_str() {
        "1:1" | "1024x1024" | "512x512" | "2048x2048" | "square" => Some("1:1".into()),
        "16:9" | "1792x1024" | "1344x768" | "landscape" => Some("16:9".into()),
        "9:16" | "1024x1792" | "768x1344" | "portrait" => Some("9:16".into()),
        "4:3" | "1152x896" => Some("4:3".into()),
        "3:4" | "896x1152" => Some("3:4".into()),
        "3:2" | "1536x1024" => Some("3:2".into()),
        "2:3" | "1024x1536" => Some("2:3".into()),
        _ => {
            if let Some((w, h)) = s.split_once(':') {
                if w.parse::<u32>().is_ok() && h.parse::<u32>().is_ok() {
                    return Some(s);
                }
            }
            None
        }
    }
}

fn gemini_action_endpoint(base: &str, clean_model: &str, action: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    let root = if trimmed.is_empty() {
        "https://generativelanguage.googleapis.com"
    } else {
        trimmed
    };
    let (root_path, root_query) = root.split_once('?').unwrap_or((root, ""));
    let root_path = root_path.trim_end_matches('/');
    let base_url = if root_path.ends_with("/v1beta/models") || root_path.ends_with("/v1/models") {
        format!("{root_path}/{clean_model}:{action}")
    } else if root_path.ends_with("/v1beta") || root_path.ends_with("/v1") {
        format!("{root_path}/models/{clean_model}:{action}")
    } else {
        format!("{root_path}/v1beta/models/{clean_model}:{action}")
    };
    let extra_query: Vec<&str> = root_query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .collect();
    if extra_query.is_empty() {
        base_url
    } else {
        format!("{base_url}?{}", extra_query.join("&"))
    }
}

fn build_openai_edits_multipart(
    route: &ModelRouteConfig,
    req: &ImageGenRequest,
    count: u8,
    size: Option<&str>,
    quality: Option<&str>,
    gpt_image: bool,
) -> (String, Vec<u8>) {
    let boundary = format!("----NolaImageBoundary{:016x}", nola_types::now_ms() as u64);
    let mut body = Vec::new();

    let push_text = |buf: &mut Vec<u8>, name: &str, val: &str| {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        buf.extend_from_slice(val.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };

    push_text(&mut body, "model", &route.model);
    push_text(&mut body, "prompt", &req.prompt);
    push_text(&mut body, "n", &count.to_string());
    if let Some(sz) = size {
        push_text(&mut body, "size", sz);
    }
    if let Some(q) = quality {
        push_text(&mut body, "quality", q);
    }
    if !gpt_image {
        push_text(&mut body, "response_format", "b64_json");
    }

    let field_name = if req.reference_images.len() > 1 {
        "image[]"
    } else {
        "image"
    };
    for (idx, img) in req.reference_images.iter().enumerate() {
        let safe_name = img
            .filename
            .replace(['"', '\r', '\n', '\\'], "_");
        let filename = if safe_name.trim().is_empty() {
            format!("reference-{idx}.png")
        } else {
            safe_name
        };
        let mime = normalize_mime(&img.mime_type);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&img.bytes);
        body.extend_from_slice(b"\r\n");
    }

    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

fn normalize_mime(mime: &str) -> String {
    let lower = mime.trim().to_ascii_lowercase();
    match lower.as_str() {
        "image/jpg" => "image/jpeg".to_string(),
        "" => "image/png".to_string(),
        _ => lower,
    }
}

fn detect_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else {
        "image/png"
    }
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let max_bytes = MAX_DOWNLOADED_IMAGE_BYTES as usize;
    let non_ws_len = input
        .bytes()
        .take_while(|&b| b != b'=')
        .filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        .count();
    let estimated_decoded = (non_ws_len / 4)
        .saturating_mul(3)
        .saturating_add((non_ws_len % 4).saturating_sub(1));
    if estimated_decoded > max_bytes {
        return Err(format!(
            "base64 image payload exceeds {} byte safety limit",
            MAX_DOWNLOADED_IMAGE_BYTES
        ));
    }
    let mut out = Vec::with_capacity(estimated_decoded);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err(format!("invalid base64 byte 0x{b:02x}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            if out.len() >= max_bytes {
                return Err(format!(
                    "base64 image payload exceeds {} byte safety limit",
                    MAX_DOWNLOADED_IMAGE_BYTES
                ));
            }
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}
