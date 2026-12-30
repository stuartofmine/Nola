// SPDX-License-Identifier: AGPL-3.0-only
//! Async video generation client (`LlmClient::generate_videos`) supporting:
//! - OpenAI Sora & OpenAI-compatible async video APIs (`/v1/videos` + poll + `/content` or URL)
//! - Google Gemini Veo (`:predictLongRunning` + operation poll + video download)
//! - Volcengine Ark Seedance (`/contents/generations/tasks` + poll)
//! - Alibaba DashScope Wan (`/services/aigc/video-generation/video-synthesis` + `/tasks/{id}` poll)
//!
//! Enforces privacy redaction, data-tier checks (`CHAT_TEXT_ONLY`), cooperative
//! cancellation during polling, and SSRF-safe DNS-pinned video download (250 MiB cap).

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nola_types::{ModelProtocol, ModelRouteConfig};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};

use crate::adapter::{extract_provider_error_message, LlmError};
use crate::client::LlmClient;
use crate::image_gen::{base64_decode, base64_encode, ReferenceImage};
use crate::privacy::{is_local_or_lan_endpoint, PrivacyRedactor};

const MAX_DOWNLOADED_VIDEO_BYTES: u64 = 250 * 1024 * 1024;
const MAX_VIDEO_POLL_DURATION: Duration = Duration::from_secs(12 * 60);
const INITIAL_POLL_INTERVAL: Duration = Duration::from_secs(2);
const MAX_POLL_INTERVAL: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct VideoGenRequest {
    pub prompt: String,
    pub reference_image: Option<ReferenceImage>,
    pub last_frame: Option<ReferenceImage>,
    pub duration_seconds: Option<u32>,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub audio: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct GeneratedVideo {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub revised_prompt: Option<String>,
    pub remote_job_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VideoGenResponse {
    pub videos: Vec<GeneratedVideo>,
    pub text: Option<String>,
}

impl LlmClient {
    /// Generate video(s) via the configured video model route.
    pub fn generate_videos(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
    ) -> Result<VideoGenResponse, LlmError> {
        self.generate_videos_cancellable(route, req, Arc::new(AtomicBool::new(false)))
    }

    /// Generate video(s) with cooperative cancellation checked throughout polling & download.
    pub fn generate_videos_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<VideoGenResponse, LlmError> {
        if cancel.load(Ordering::Acquire) {
            return Err(LlmError::Cancelled);
        }
        if req.prompt.trim().is_empty() {
            return Err(LlmError::Wire("video generation prompt cannot be empty".into()));
        }
        if route.receives_only_chat_text() {
            return Err(LlmError::Wire(nola_types::data_tier::CHAT_TEXT_ONLY.into()));
        }

        let mut redacted = req.clone();
        if self.privacy_redaction {
            redacted.prompt = PrivacyRedactor::redact_text_for_route(route, &req.prompt);
            if let Some(ref mut img) = redacted.reference_image {
                img.filename = PrivacyRedactor::redact_text_for_route(route, &img.filename);
            }
            if let Some(ref mut img) = redacted.last_frame {
                img.filename = PrivacyRedactor::redact_text_for_route(route, &img.filename);
            }
        }

        match route.protocol {
            ModelProtocol::Gemini => self.generate_video_gemini_veo(route, &redacted, &cancel),
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses => {
                let ep_lc = route.endpoint.to_ascii_lowercase();
                let model_lc = route.model.to_ascii_lowercase();
                if ep_lc.contains("volces.com") || ep_lc.contains("ark.") || model_lc.contains("seedance") {
                    self.generate_video_volcengine_ark(route, &redacted, &cancel)
                } else if ep_lc.contains("dashscope") || model_lc.starts_with("wan") || model_lc.contains("/wan") {
                    self.generate_video_dashscope_wan(route, &redacted, &cancel)
                } else {
                    self.generate_video_openai_sora(route, &redacted, &cancel)
                }
            }
            ModelProtocol::SiwcResponses => Err(LlmError::Wire(
                "ChatGPT Plan sign-in does not support direct API video generation. Configure an OpenAI, Gemini (Veo), Volcengine Ark (Seedance), or DashScope (Wan) API key connection for video generation."
                    .into(),
            )),
            ModelProtocol::AnthropicMessages | ModelProtocol::AntigravityAcp => Err(LlmError::Wire(format!(
                "Protocol '{}' does not provide a video generation endpoint. Configure an OpenAI (Sora), Gemini (Veo), Volcengine Ark (Seedance), DashScope (Wan), or OpenAI-compatible video model.",
                route.protocol.as_str()
            ))),
        }
    }

    fn generate_video_openai_sora(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
        cancel: &Arc<AtomicBool>,
    ) -> Result<VideoGenResponse, LlmError> {
        let base = openai_v1_base(&route.endpoint);
        let submit_url = format!("{base}/videos");
        let headers = build_headers(route, Some(("Authorization", bearer_value(&route.api_key))), "application/json")?;

        let mut body = json!({
            "model": route.model,
            "prompt": req.prompt,
        });
        if let Some(secs) = req.duration_seconds {
            body["seconds"] = json!(secs.to_string());
        }
        if let Some(size) = resolve_openai_video_size(req.aspect_ratio.as_deref(), req.resolution.as_deref()) {
            body["size"] = json!(size);
        }
        if let Some(ref img) = req.reference_image {
            body["input_reference"] = json!(format!("data:{};base64,{}", img.mime_type, base64_encode(&img.bytes)));
        }

        let created = self.send_json_cancellable(&submit_url, "POST", headers.clone(), Some(&body), cancel)?;
        // Support synchronous/proxy endpoints that return a video URL or base64 directly.
        if let Some(direct) = self.extract_direct_video_result(route, &created, None, cancel)? {
            return Ok(direct);
        }

        let job_id = created
            .get("id")
            .or_else(|| created.get("task_id"))
            .or_else(|| created.pointer("/data/id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LlmError::Wire("video generation endpoint did not return a job id or video payload".into()))?
            .to_string();

        let status_url = format!("{base}/videos/{job_id}");
        let started = Instant::now();
        let mut interval = INITIAL_POLL_INTERVAL;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(LlmError::Cancelled);
            }
            if started.elapsed() > MAX_VIDEO_POLL_DURATION {
                return Err(LlmError::Wire(format!("video generation job '{job_id}' timed out")));
            }
            let poll = self.send_json_cancellable(&status_url, "GET", headers.clone(), None, cancel)?;
            let status = poll
                .get("status")
                .or_else(|| poll.pointer("/data/status"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();

            match status.as_str() {
                "completed" | "succeeded" | "success" | "done" => {
                    if let Some(direct) = self.extract_direct_video_result(route, &poll, Some(job_id.clone()), cancel)? {
                        return Ok(direct);
                    }
                    let content_url = format!("{base}/videos/{job_id}/content");
                    let (bytes, mime) = self.download_video_bytes(
                        route,
                        &content_url,
                        Some(("Authorization", bearer_value(&route.api_key))),
                        cancel,
                    )?;
                    let mime_type = resolve_video_mime(&bytes, mime.as_deref());
                    return Ok(VideoGenResponse {
                        videos: vec![GeneratedVideo {
                            bytes,
                            mime_type,
                            duration_seconds: poll.get("seconds").and_then(parse_f64),
                            width: poll.get("width").and_then(Value::as_u64).map(|v| v as u32),
                            height: poll.get("height").and_then(Value::as_u64).map(|v| v as u32),
                            revised_prompt: poll.get("revised_prompt").and_then(Value::as_str).map(ToString::to_string),
                            remote_job_id: Some(job_id),
                        }],
                        text: None,
                    });
                }
                "failed" | "error" | "cancelled" | "canceled" => {
                    let msg = poll
                        .pointer("/error/message")
                        .or_else(|| poll.get("error").and_then(|v| v.as_str().map(|_| v)))
                        .or_else(|| poll.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("video generation job failed");
                    return Err(LlmError::Wire(format!("video generation failed ({status}): {msg}")));
                }
                _ => {
                    sleep_cancellable(cancel, interval)?;
                    interval = (interval + Duration::from_secs(1)).min(MAX_POLL_INTERVAL);
                }
            }
        }
    }

    fn generate_video_gemini_veo(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
        cancel: &Arc<AtomicBool>,
    ) -> Result<VideoGenResponse, LlmError> {
        let base = gemini_v1beta_base(&route.endpoint);
        let model = route.model.trim().trim_start_matches("models/");
        let submit_url = format!("{base}/models/{model}:predictLongRunning");
        let headers = build_headers(route, Some(("x-goog-api-key", route.api_key.trim().to_string())), "application/json")?;

        let mut instance = json!({ "prompt": req.prompt });
        if let Some(ref img) = req.reference_image {
            instance["image"] = json!({
                "bytesBase64Encoded": base64_encode(&img.bytes),
                "mimeType": img.mime_type,
            });
        }
        if let Some(ref last) = req.last_frame {
            instance["lastFrame"] = json!({
                "bytesBase64Encoded": base64_encode(&last.bytes),
                "mimeType": last.mime_type,
            });
        }
        let mut parameters = serde_json::Map::new();
        if let Some(ar) = req.aspect_ratio.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parameters.insert("aspectRatio".into(), json!(ar));
        }
        if let Some(res) = req.resolution.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parameters.insert("resolution".into(), json!(res));
        }
        if let Some(secs) = req.duration_seconds {
            parameters.insert("durationSeconds".into(), json!(secs));
        }
        if let Some(audio) = req.audio {
            parameters.insert("generateAudio".into(), json!(audio));
        }

        let mut body = json!({ "instances": [instance] });
        if !parameters.is_empty() {
            body["parameters"] = Value::Object(parameters);
        }

        let op = self.send_json_cancellable(&submit_url, "POST", headers.clone(), Some(&body), cancel)?;
        let op_name = op
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LlmError::Wire("Gemini Veo did not return a long-running operation name".into()))?
            .to_string();

        let poll_url = if op_name.starts_with("http://") || op_name.starts_with("https://") {
            op_name.clone()
        } else {
            format!("{base}/{}", op_name.trim_start_matches('/'))
        };

        let started = Instant::now();
        let mut interval = INITIAL_POLL_INTERVAL;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(LlmError::Cancelled);
            }
            if started.elapsed() > MAX_VIDEO_POLL_DURATION {
                return Err(LlmError::Wire(format!("Gemini Veo operation '{op_name}' timed out")));
            }
            let poll = self.send_json_cancellable(&poll_url, "GET", headers.clone(), None, cancel)?;
            if let Some(err) = poll.get("error") {
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("Gemini Veo operation failed");
                return Err(LlmError::Wire(format!("Gemini Veo failed: {msg}")));
            }
            if poll.get("done").and_then(Value::as_bool) == Some(true) {
                let samples = poll
                    .pointer("/response/generateVideoResponse/generatedSamples")
                    .or_else(|| poll.pointer("/response/generatedVideos"))
                    .or_else(|| poll.pointer("/response/videos"))
                    .and_then(Value::as_array)
                    .ok_or_else(|| LlmError::Wire("Gemini Veo completed without generated video samples".into()))?;
                let mut videos = Vec::new();
                for item in samples {
                    let video_obj = item.get("video").unwrap_or(item);
                    if let Some(b64) = video_obj
                        .get("bytesBase64Encoded")
                        .or_else(|| video_obj.get("bytes_base64_encoded"))
                        .and_then(Value::as_str)
                    {
                        let bytes = base64_decode(b64.trim())
                            .map_err(|e| LlmError::Wire(format!("invalid base64 video from Gemini Veo: {e}")))?;
                        let mime_type = resolve_video_mime(&bytes, video_obj.get("mimeType").and_then(Value::as_str));
                        videos.push(GeneratedVideo {
                            bytes,
                            mime_type,
                            duration_seconds: req.duration_seconds.map(f64::from),
                            width: None,
                            height: None,
                            revised_prompt: None,
                            remote_job_id: Some(op_name.clone()),
                        });
                    } else if let Some(uri) = video_obj.get("uri").and_then(Value::as_str) {
                        let (bytes, mime) = self.download_video_bytes(
                            route,
                            uri,
                            Some(("x-goog-api-key", route.api_key.trim().to_string())),
                            cancel,
                        )?;
                        let mime_type = resolve_video_mime(&bytes, mime.as_deref());
                        videos.push(GeneratedVideo {
                            bytes,
                            mime_type,
                            duration_seconds: req.duration_seconds.map(f64::from),
                            width: None,
                            height: None,
                            revised_prompt: None,
                            remote_job_id: Some(op_name.clone()),
                        });
                    }
                }
                if videos.is_empty() {
                    return Err(LlmError::Wire("Gemini Veo response contained no downloadable video".into()));
                }
                return Ok(VideoGenResponse { videos, text: None });
            }
            sleep_cancellable(cancel, interval)?;
            interval = (interval + Duration::from_secs(2)).min(MAX_POLL_INTERVAL);
        }
    }

    fn generate_video_volcengine_ark(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
        cancel: &Arc<AtomicBool>,
    ) -> Result<VideoGenResponse, LlmError> {
        let base = route.endpoint.trim().trim_end_matches('/');
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        let submit_url = format!("{base}/contents/generations/tasks");
        let headers = build_headers(route, Some(("Authorization", bearer_value(&route.api_key))), "application/json")?;

        let mut prompt_text = req.prompt.clone();
        if let Some(ar) = req.aspect_ratio.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !prompt_text.contains("--ratio") {
                prompt_text.push_str(&format!(" --ratio {ar}"));
            }
        }
        if let Some(secs) = req.duration_seconds {
            if !prompt_text.contains("--dur") {
                prompt_text.push_str(&format!(" --dur {secs}"));
            }
        }
        if let Some(res) = req.resolution.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !prompt_text.contains("--rs") {
                prompt_text.push_str(&format!(" --rs {res}"));
            }
        }

        let mut content = vec![json!({ "type": "text", "text": prompt_text })];
        if let Some(ref img) = req.reference_image {
            content.push(json!({
                "type": "image_url",
                "role": "first_frame",
                "image_url": { "url": format!("data:{};base64,{}", img.mime_type, base64_encode(&img.bytes)) }
            }));
        }
        if let Some(ref last) = req.last_frame {
            content.push(json!({
                "type": "image_url",
                "role": "last_frame",
                "image_url": { "url": format!("data:{};base64,{}", last.mime_type, base64_encode(&last.bytes)) }
            }));
        }
        let body = json!({ "model": route.model, "content": content });
        let created = self.send_json_cancellable(&submit_url, "POST", headers.clone(), Some(&body), cancel)?;
        let task_id = created
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LlmError::Wire("Volcengine Ark did not return a video task id".into()))?
            .to_string();

        let poll_url = format!("{base}/contents/generations/tasks/{task_id}");
        let started = Instant::now();
        let mut interval = INITIAL_POLL_INTERVAL;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(LlmError::Cancelled);
            }
            if started.elapsed() > MAX_VIDEO_POLL_DURATION {
                return Err(LlmError::Wire(format!("Volcengine Ark video task '{task_id}' timed out")));
            }
            let poll = self.send_json_cancellable(&poll_url, "GET", headers.clone(), None, cancel)?;
            let status = poll.get("status").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            match status.as_str() {
                "succeeded" | "completed" => {
                    let url = poll
                        .pointer("/content/video_url")
                        .or_else(|| poll.pointer("/content/url"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| LlmError::Wire("Volcengine Ark task succeeded without content.video_url".into()))?;
                    let (bytes, mime) = self.download_video_bytes(route, url, None, cancel)?;
                    return Ok(VideoGenResponse {
                        videos: vec![GeneratedVideo {
                            mime_type: resolve_video_mime(&bytes, mime.as_deref()),
                            bytes,
                            duration_seconds: poll.get("duration").and_then(parse_f64),
                            width: None,
                            height: None,
                            revised_prompt: None,
                            remote_job_id: Some(task_id),
                        }],
                        text: None,
                    });
                }
                "failed" | "cancelled" | "canceled" | "expired" => {
                    let msg = poll.pointer("/error/message").and_then(Value::as_str).unwrap_or("video task failed");
                    return Err(LlmError::Wire(format!("Volcengine Ark video generation failed ({status}): {msg}")));
                }
                _ => {
                    sleep_cancellable(cancel, interval)?;
                    interval = (interval + Duration::from_secs(2)).min(MAX_POLL_INTERVAL);
                }
            }
        }
    }

    fn generate_video_dashscope_wan(
        &self,
        route: &ModelRouteConfig,
        req: &VideoGenRequest,
        cancel: &Arc<AtomicBool>,
    ) -> Result<VideoGenResponse, LlmError> {
        let base = dashscope_api_base(&route.endpoint);
        let submit_url = format!("{base}/services/aigc/video-generation/video-synthesis");
        let mut headers = build_headers(route, Some(("Authorization", bearer_value(&route.api_key))), "application/json")?;
        headers.insert(HeaderName::from_static("x-dashscope-async"), HeaderValue::from_static("enable"));

        let mut input = json!({ "prompt": req.prompt });
        if let Some(ref img) = req.reference_image {
            input["img_url"] = json!(format!("data:{};base64,{}", img.mime_type, base64_encode(&img.bytes)));
        }
        let mut parameters = serde_json::Map::new();
        if let Some(size) = resolve_dashscope_video_size(req.aspect_ratio.as_deref(), req.resolution.as_deref()) {
            parameters.insert("size".into(), json!(size));
        }
        if let Some(secs) = req.duration_seconds {
            parameters.insert("duration".into(), json!(secs));
        }
        if let Some(audio) = req.audio {
            parameters.insert("audio".into(), json!(audio));
        }
        let body = json!({
            "model": route.model,
            "input": input,
            "parameters": Value::Object(parameters),
        });
        let created = self.send_json_cancellable(&submit_url, "POST", headers.clone(), Some(&body), cancel)?;
        let task_id = created
            .pointer("/output/task_id")
            .or_else(|| created.get("task_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LlmError::Wire("DashScope did not return output.task_id".into()))?
            .to_string();

        let poll_url = format!("{base}/tasks/{task_id}");
        let poll_headers = build_headers(route, Some(("Authorization", bearer_value(&route.api_key))), "application/json")?;
        let started = Instant::now();
        let mut interval = INITIAL_POLL_INTERVAL;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(LlmError::Cancelled);
            }
            if started.elapsed() > MAX_VIDEO_POLL_DURATION {
                return Err(LlmError::Wire(format!("DashScope video task '{task_id}' timed out")));
            }
            let poll = self.send_json_cancellable(&poll_url, "GET", poll_headers.clone(), None, cancel)?;
            let status = poll
                .pointer("/output/task_status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_uppercase();
            match status.as_str() {
                "SUCCEEDED" => {
                    let url = poll
                        .pointer("/output/video_url")
                        .and_then(Value::as_str)
                        .ok_or_else(|| LlmError::Wire("DashScope task succeeded without output.video_url".into()))?;
                    let (bytes, mime) = self.download_video_bytes(route, url, None, cancel)?;
                    return Ok(VideoGenResponse {
                        videos: vec![GeneratedVideo {
                            mime_type: resolve_video_mime(&bytes, mime.as_deref()),
                            bytes,
                            duration_seconds: req.duration_seconds.map(f64::from),
                            width: None,
                            height: None,
                            revised_prompt: poll.pointer("/output/actual_prompt").and_then(Value::as_str).map(ToString::to_string),
                            remote_job_id: Some(task_id),
                        }],
                        text: None,
                    });
                }
                "FAILED" | "CANCELED" | "CANCELLED" => {
                    let msg = poll
                        .pointer("/output/message")
                        .or_else(|| poll.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("DashScope video task failed");
                    return Err(LlmError::Wire(format!("DashScope video generation failed ({status}): {msg}")));
                }
                _ => {
                    sleep_cancellable(cancel, interval)?;
                    interval = (interval + Duration::from_secs(2)).min(MAX_POLL_INTERVAL);
                }
            }
        }
    }

    fn extract_direct_video_result(
        &self,
        route: &ModelRouteConfig,
        payload: &Value,
        job_id: Option<String>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<VideoGenResponse>, LlmError> {
        let direct_url = payload
            .get("video_url")
            .or_else(|| payload.get("url"))
            .or_else(|| payload.pointer("/data/0/url"))
            .or_else(|| payload.pointer("/output/video_url"))
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"));
        if let Some(url) = direct_url {
            let (bytes, mime) = self.download_video_bytes(route, url, None, cancel)?;
            return Ok(Some(VideoGenResponse {
                videos: vec![GeneratedVideo {
                    mime_type: resolve_video_mime(&bytes, mime.as_deref()),
                    bytes,
                    duration_seconds: payload.get("seconds").or_else(|| payload.get("duration")).and_then(parse_f64),
                    width: payload.get("width").and_then(Value::as_u64).map(|v| v as u32),
                    height: payload.get("height").and_then(Value::as_u64).map(|v| v as u32),
                    revised_prompt: payload.get("revised_prompt").and_then(Value::as_str).map(ToString::to_string),
                    remote_job_id: job_id,
                }],
                text: None,
            }));
        }
        let direct_b64 = payload
            .get("b64_json")
            .or_else(|| payload.get("video_base64"))
            .or_else(|| payload.pointer("/data/0/b64_json"))
            .and_then(Value::as_str);
        if let Some(b64) = direct_b64 {
            let bytes = base64_decode(b64.trim())
                .map_err(|e| LlmError::Wire(format!("invalid base64 video payload: {e}")))?;
            return Ok(Some(VideoGenResponse {
                videos: vec![GeneratedVideo {
                    mime_type: resolve_video_mime(&bytes, payload.get("mime_type").and_then(Value::as_str)),
                    bytes,
                    duration_seconds: payload.get("seconds").or_else(|| payload.get("duration")).and_then(parse_f64),
                    width: payload.get("width").and_then(Value::as_u64).map(|v| v as u32),
                    height: payload.get("height").and_then(Value::as_u64).map(|v| v as u32),
                    revised_prompt: payload.get("revised_prompt").and_then(Value::as_str).map(ToString::to_string),
                    remote_job_id: job_id,
                }],
                text: None,
            }));
        }
        Ok(None)
    }

    fn send_json_cancellable(
        &self,
        url: &str,
        method: &str,
        headers: HeaderMap,
        body: Option<&Value>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value, LlmError> {
        if cancel.load(Ordering::Acquire) {
            return Err(LlmError::Cancelled);
        }
        let client = self.client_for_url(url);
        let req = match method {
            "POST" => {
                let b = client.post(url).headers(headers);
                if let Some(payload) = body { b.json(payload) } else { b }
            }
            _ => client.get(url).headers(headers),
        };
        let resp = req.send().map_err(|e| LlmError::Http(format!("video API request failed: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp.text().map_err(|e| LlmError::Http(format!("failed reading video API response: {e}")))?;
        if !(200..300).contains(&status) {
            let detail = extract_provider_error_message(&text);
            return Err(LlmError::Status { status, body: detail });
        }
        serde_json::from_str(&text)
            .map_err(|e| LlmError::Wire(format!("invalid JSON from video generation endpoint: {e}")))
    }

    fn download_video_bytes(
        &self,
        route: &ModelRouteConfig,
        raw_url: &str,
        extra_auth: Option<(&str, String)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Vec<u8>, Option<String>), LlmError> {
        if cancel.load(Ordering::Acquire) {
            return Err(LlmError::Cancelled);
        }
        let parsed = reqwest::Url::parse(raw_url)
            .map_err(|e| LlmError::Wire(format!("invalid generated video URL: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(LlmError::Wire(format!("refusing to fetch video from scheme '{}'", parsed.scheme())));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(LlmError::Wire("refusing to fetch video URL with embedded credentials".into()));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| LlmError::Wire("generated video URL missing host".into()))?;
        let allow_local = is_local_or_lan_endpoint(&route.endpoint);
        let mut pinned_host_addrs: Option<(String, Vec<SocketAddr>)> = None;

        if !allow_local {
            if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
                if is_non_public_ip(ip) {
                    return Err(LlmError::Wire("refusing to fetch generated video from non-public IP".into()));
                }
            } else {
                let port = parsed.port_or_known_default().unwrap_or(443);
                let addrs: Vec<SocketAddr> = (host, port)
                    .to_socket_addrs()
                    .map_err(|e| LlmError::Wire(format!("DNS resolution failed for video host '{host}': {e}")))?
                    .collect();
                if addrs.is_empty() {
                    return Err(LlmError::Wire(format!("DNS returned no addresses for video host '{host}'")));
                }
                for addr in &addrs {
                    if is_non_public_ip(addr.ip()) {
                        return Err(LlmError::Wire("refusing to fetch generated video resolving to non-public IP".into()));
                    }
                }
                pinned_host_addrs = Some((host.to_string(), addrs));
            }
        }

        let mut req_builder = if let Some((h, addrs)) = pinned_host_addrs {
            let client = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(20))
                .timeout(Duration::from_secs(180))
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&h, &addrs)
                .build()
                .map_err(|e| LlmError::Http(format!("failed to build video download client: {e}")))?;
            client.get(raw_url)
        } else {
            self.client_for_url(raw_url).get(raw_url)
        };

        // Attach route auth only when downloading from the same origin as the route endpoint.
        let same_origin = reqwest::Url::parse(&route.endpoint)
            .ok()
            .is_some_and(|ep| ep.host_str() == parsed.host_str() && ep.port_or_known_default() == parsed.port_or_known_default());
        if same_origin {
            if let Some((k, v)) = extra_auth {
                if !v.is_empty() {
                    req_builder = req_builder.header(k, v);
                }
            }
        }

        let resp = req_builder
            .send()
            .map_err(|e| LlmError::Http(format!("failed to download generated video: {e}")))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(LlmError::Status { status, body: format!("video download returned HTTP {status}") });
        }
        let header_mime = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut buf = Vec::new();
        let mut reader = resp.take(MAX_DOWNLOADED_VIDEO_BYTES + 1);
        let mut chunk = [0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(LlmError::Cancelled);
            }
            let n = reader
                .read(&mut chunk)
                .map_err(|e| LlmError::Http(format!("failed reading generated video bytes: {e}")))?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() as u64 > MAX_DOWNLOADED_VIDEO_BYTES {
                return Err(LlmError::Wire(format!(
                    "generated video exceeds {} MiB safety limit",
                    MAX_DOWNLOADED_VIDEO_BYTES / (1024 * 1024)
                )));
            }
        }
        if buf.is_empty() {
            return Err(LlmError::Wire("downloaded video payload is empty (0 bytes)".into()));
        }
        Ok((buf, header_mime))
    }
}

fn sleep_cancellable(cancel: &Arc<AtomicBool>, total: Duration) -> Result<(), LlmError> {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            return Err(LlmError::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(200)));
    }
    Ok(())
}

fn openai_v1_base(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let base = trimmed
        .strip_suffix("/chat/completions")
        .or_else(|| trimmed.strip_suffix("/responses"))
        .unwrap_or(trimmed);
    if base.ends_with("/v1") || base.contains("/v1/") {
        base.to_string()
    } else {
        format!("{base}/v1")
    }
}

fn gemini_v1beta_base(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1beta") || trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1beta")
    }
}

fn dashscope_api_base(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if let Some(prefix) = trimmed.split("/compatible-mode").next() {
        if !prefix.is_empty() && prefix != trimmed {
            return format!("{prefix}/api/v1");
        }
    }
    if trimmed.ends_with("/api/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/api/v1")
    }
}

fn resolve_openai_video_size(aspect_ratio: Option<&str>, resolution: Option<&str>) -> Option<String> {
    if let Some(res) = resolution.map(str::trim).filter(|s| s.contains('x') || s.contains('X')) {
        return Some(res.to_ascii_lowercase());
    }
    let high = resolution.is_some_and(|r| r.contains("1080"));
    match aspect_ratio.map(str::trim) {
        Some("9:16") => Some(if high { "1080x1920" } else { "720x1280" }.into()),
        Some("1:1") => Some(if high { "1080x1080" } else { "720x720" }.into()),
        Some("16:9") => Some(if high { "1920x1080" } else { "1280x720" }.into()),
        _ => None,
    }
}

fn resolve_dashscope_video_size(aspect_ratio: Option<&str>, resolution: Option<&str>) -> Option<String> {
    if let Some(res) = resolution.map(str::trim).filter(|s| s.contains('*')) {
        return Some(res.to_string());
    }
    match aspect_ratio.map(str::trim) {
        Some("9:16") => Some("720*1280".into()),
        Some("1:1") => Some("960*960".into()),
        Some("16:9") => Some("1280*720".into()),
        _ => None,
    }
}

fn resolve_video_mime(bytes: &[u8], header_mime: Option<&str>) -> String {
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm".into();
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if &bytes[8..12] == b"qt  " {
            return "video/quicktime".into();
        }
        return "video/mp4".into();
    }
    if let Some(h) = header_mime {
        let lc = h.trim().to_ascii_lowercase();
        if matches!(lc.as_str(), "video/mp4" | "video/webm" | "video/quicktime") {
            return lc;
        }
    }
    "video/mp4".into()
}

fn parse_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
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
    if trimmed.is_empty() { String::new() } else { format!("Bearer {trimmed}") }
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
            || matches!(key_lc.as_str(), "content-type" | "authorization" | "x-api-key" | "x-goog-api-key")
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
