// SPDX-License-Identifier: AGPL-3.0-only
//! Makes videos. Every provider takes a job and is asked about it until the video is there:
//! - `/videos` as OpenAI had it, and as most gateways still offer it
//! - Google Gemini: Omni (`/interactions`, answers at once) and Veo (`:predictLongRunning`)
//! - Volcengine Ark: Seedance (`/contents/generations/tasks`)
//! - Alibaba Cloud: Wan (`/services/aigc/video-generation/video-synthesis`)

use nola_types::{ModelProtocol, ModelRouteConfig};
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::Url;
use serde_json::{json, Value};

use crate::adapter::LlmError;
use crate::client::LlmClient;
use crate::image_gen::{openai_endpoint, ReferenceImage};
use crate::media_http::{base64_decode, base64_encode, bearer_value, build_headers, Cancel};
use crate::privacy::PrivacyRedactor;

const MAX_VIDEO_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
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

/// Where a provider keeps a finished video.
enum Place { Address(String), Base64(String) }

impl LlmClient {
    /// Generate a video with the configured model. `cancel` ends the wait, not the job of the provider.
    pub fn generate_videos(&self, route: &ModelRouteConfig, req: &VideoGenRequest, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        if req.prompt.trim().is_empty() { return Err(LlmError::Wire("video generation prompt cannot be empty".into())); }
        if route.receives_only_chat_text() { return Err(LlmError::Wire(nola_types::data_tier::CHAT_TEXT_ONLY.into())); }
        let mut req = req.clone();
        for text in [&mut req.aspect_ratio, &mut req.resolution] { *text = text.take().map(|text| text.trim().to_ascii_lowercase()).filter(|text| !text.is_empty()); }
        if self.privacy_redaction { req.prompt = PrivacyRedactor::redact_text_for_route(route, &req.prompt); }
        let model = route.model.trim().trim_start_matches("models/").to_ascii_lowercase();
        let endpoint = route.endpoint.to_ascii_lowercase();
        let host = Url::parse(&endpoint).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
        match route.protocol {
            ModelProtocol::Gemini if model.starts_with("gemini-") => self.video_by_omni(route, &req, cancel),
            ModelProtocol::Gemini => self.video_by_veo(route, &req, cancel),
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses if ["volces.com", "bytepluses.com"].iter().any(|name| host.ends_with(name)) || endpoint.trim_end_matches('/').ends_with("/api/v3") =>
                self.video_by_ark(route, &req, cancel),
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses if host.ends_with("aliyuncs.com") || endpoint.contains("/compatible-mode") =>
                self.video_by_wan(route, &req, &model, cancel),
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses => self.video_by_openai(route, &req, cancel),
            protocol => Err(LlmError::Wire(format!("protocol '{}' does not support video generation", protocol.as_str()))),
        }
    }

    fn video_by_openai(&self, route: &ModelRouteConfig, req: &VideoGenRequest, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        let videos = openai_endpoint(&route.endpoint, "/videos");
        let auth = ("Authorization", bearer_value(&route.api_key));
        let headers = build_headers(route, Some(auth.clone()), "application/json")?;
        let mut body = json!({ "model": route.model, "prompt": req.prompt });
        if let Some(seconds) = req.duration_seconds { body["seconds"] = json!(seconds.to_string()); }
        if let Some(size) = video_size(req, 'x') { body["size"] = json!(size); }
        if let Some(image) = &req.reference_image { body["input_reference"] = json!(data_uri(image)); }

        // Some gateways answer with the video itself.
        let place = |answer: &Value| {
            let word = |paths: &[&str]| paths.iter().find_map(|path| answer.pointer(path)?.as_str()).filter(|word| !word.trim().is_empty()).map(str::to_owned);
            word(&["/video_url", "/url", "/data/0/url", "/data/video_url", "/output/video_url"]).filter(|url| url.starts_with("http")).map(Place::Address)
                .or_else(|| word(&["/b64_json", "/video_base64", "/data/0/b64_json"]).map(Place::Base64))
        };
        let finish = |answer: &Value, place: Place, job: Option<String>| {
            let size = |name: &str| answer[name].as_u64().map(|size| size as u32);
            let mut video = self.fetch_video(route, place, auth.clone(), job, cancel)?;
            video.duration_seconds = seconds_of(&answer["seconds"]).or_else(|| seconds_of(&answer["duration"]));
            (video.width, video.height) = (size("width"), size("height"));
            video.revised_prompt = answer["revised_prompt"].as_str().map(str::to_owned);
            Ok(one(video))
        };
        let created = self.media_json(&videos, &headers, Some(&body), cancel)?;
        if let Some(place) = place(&created) { return finish(&created, place, None); }
        let job = job_id(&created, &["/id", "/task_id", "/data/id", "/data/task_id"])?;
        let address = format!("{videos}/{job}");
        let done = self.media_job(&address, &headers, cancel, |answer| {
            let status = answer["status"].as_str().or_else(|| answer.pointer("/data/status")?.as_str()).unwrap_or_default().to_ascii_lowercase();
            match status.as_str() {
                "completed" | "succeeded" | "success" | "done" => Ok(Some(answer.clone())),
                "failed" | "failure" | "error" | "cancelled" | "canceled" | "expired" => Err(failed(answer, &["/error/message", "/error", "/message", "/data/error/message", "/data/fail_reason"])),
                _ => Ok(None),
            }
        })?;
        let place = place(&done).unwrap_or_else(|| Place::Address(format!("{address}/content")));
        finish(&done, place, Some(job))
    }

    fn video_by_omni(&self, route: &ModelRouteConfig, req: &VideoGenRequest, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        let auth = ("x-goog-api-key", route.api_key.trim().to_owned());
        let headers = build_headers(route, Some(auth.clone()), "application/json")?;
        let mut format = json!({ "type": "video" });
        if let Some(seconds) = req.duration_seconds { format["duration"] = json!(format!("{}s", seconds.clamp(3, 15))); }
        if let Some(ratio) = req.aspect_ratio.as_deref().filter(|ratio| matches!(*ratio, "16:9" | "9:16")) { format["aspect_ratio"] = json!(ratio); }
        if let Some(lines) = lines_of(req) { format["resolution"] = json!(if lines >= 2160 { "4k".to_owned() } else { format!("{lines}p") }); }
        // The first frame, the last one, and what to make of them.
        let mut input: Vec<Value> = [&req.reference_image, &req.last_frame].into_iter().flatten()
            .map(|image| json!({ "type": "image", "mime_type": image.mime_type, "data": base64_encode(&image.bytes) })).collect();
        let input = if input.is_empty() { json!(req.prompt) } else { input.push(json!({ "type": "text", "text": req.prompt })); json!(input) };
        let body = json!({ "model": route.model.trim().trim_start_matches("models/"), "input": input, "response_format": format });
        let answer = self.media_json(&format!("{}/interactions", gemini_base(&route.endpoint)), &headers, Some(&body), cancel)?;

        let said: Vec<&Value> = answer["steps"].as_array().into_iter().flatten().filter(|step| step["type"] == "model_output")
            .flat_map(|step| step["content"].as_array().into_iter().flatten()).collect();
        let text: Vec<&str> = said.iter().filter_map(|part| part["text"].as_str()).map(str::trim).filter(|text| !text.is_empty()).collect();
        let mut videos = Vec::new();
        for part in said.iter().filter(|part| part["type"] == "video") {
            let place = match (part["data"].as_str(), part["uri"].as_str()) {
                (Some(data), _) if !data.is_empty() => Place::Base64(data.into()),
                (_, Some(uri)) => Place::Address(uri.into()),
                _ => continue,
            };
            videos.push(self.fetch_video(route, place, auth.clone(), answer["id"].as_str().map(str::to_owned), cancel)?);
        }
        if videos.is_empty() {
            return Err(if text.is_empty() { failed(&answer, &["/error/message", "/status"]) } else { LlmError::Wire(format!("the model answered without a video: {}", text.join(" "))) });
        }
        Ok(VideoGenResponse { videos, text: (!text.is_empty()).then(|| text.join("\n")) })
    }

    fn video_by_veo(&self, route: &ModelRouteConfig, req: &VideoGenRequest, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        let base = gemini_base(&route.endpoint);
        let auth = ("x-goog-api-key", route.api_key.trim().to_owned());
        let headers = build_headers(route, Some(auth.clone()), "application/json")?;
        let mut instance = json!({ "prompt": req.prompt });
        for (name, image) in [("image", &req.reference_image), ("lastFrame", &req.last_frame)] {
            if let Some(image) = image { instance[name] = json!({ "bytesBase64Encoded": base64_encode(&image.bytes), "mimeType": image.mime_type }); }
        }
        let mut parameters = json!({});
        if let Some(ratio) = &req.aspect_ratio { parameters["aspectRatio"] = json!(ratio); }
        if let Some(lines) = lines_of(req) { parameters["resolution"] = json!(format!("{lines}p")); }
        if let Some(seconds) = req.duration_seconds { parameters["durationSeconds"] = json!(seconds); }
        if let Some(audio) = req.audio { parameters["generateAudio"] = json!(audio); }
        let model = route.model.trim().trim_start_matches("models/");
        let created = self.media_json(&format!("{base}/models/{model}:predictLongRunning"), &headers, Some(&json!({ "instances": [instance], "parameters": parameters })), cancel)?;
        // The name of the job is a path. Were it an address, the key would go there.
        let job = job_id(&created, &["/name"])?;
        if job.contains("://") { return Err(LlmError::Wire("the provider named a job at an unknown place".into())); }
        let done = self.media_job(&format!("{base}/{}", job.trim_start_matches('/')), &headers, cancel, |answer| {
            if !answer["error"].is_null() { return Err(failed(answer, &["/error/message"])); }
            Ok((answer["done"] == true).then(|| answer.clone()))
        })?;
        let samples = ["/response/generateVideoResponse/generatedSamples", "/response/generatedVideos", "/response/videos"].iter().find_map(|path| done.pointer(path)?.as_array());
        let mut videos = Vec::new();
        for sample in samples.into_iter().flatten() {
            let video = sample.get("video").unwrap_or(sample);
            let place = match (video["bytesBase64Encoded"].as_str(), video["uri"].as_str()) {
                (Some(data), _) => Place::Base64(data.into()),
                (_, Some(uri)) => Place::Address(uri.into()),
                _ => continue,
            };
            let mut video = self.fetch_video(route, place, auth.clone(), Some(job.clone()), cancel)?;
            video.duration_seconds = req.duration_seconds.map(f64::from);
            videos.push(video);
        }
        // Google leaves out what its filters found, and says why.
        if videos.is_empty() { return Err(failed(&done, &["/response/generateVideoResponse/raiMediaFilteredReasons/0"])); }
        Ok(VideoGenResponse { videos, text: None })
    }

    fn video_by_ark(&self, route: &ModelRouteConfig, req: &VideoGenRequest, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        let base = route.endpoint.trim().trim_end_matches('/');
        let jobs = format!("{}/contents/generations/tasks", base.strip_suffix("/chat/completions").or_else(|| base.strip_suffix("/responses")).unwrap_or(base));
        let auth = ("Authorization", bearer_value(&route.api_key));
        let headers = build_headers(route, Some(auth.clone()), "application/json")?;
        let mut content = vec![json!({ "type": "text", "text": req.prompt })];
        for (role, image) in [("first_frame", &req.reference_image), ("last_frame", &req.last_frame)] {
            if let Some(image) = image { content.push(json!({ "type": "image_url", "role": role, "image_url": { "url": data_uri(image) } })); }
        }
        let mut body = json!({ "model": route.model, "content": content });
        if let Some(ratio) = &req.aspect_ratio { body["ratio"] = json!(ratio); }
        if let Some(lines) = lines_of(req) { body["resolution"] = json!(if lines >= 2160 { "4k".to_owned() } else { format!("{lines}p") }); }
        if let Some(seconds) = req.duration_seconds { body["duration"] = json!(seconds); }
        if let Some(audio) = req.audio { body["generate_audio"] = json!(audio); }
        let job = job_id(&self.media_json(&jobs, &headers, Some(&body), cancel)?, &["/id"])?;
        let done = self.media_job(&format!("{jobs}/{job}"), &headers, cancel, |answer| match answer["status"].as_str().unwrap_or_default() {
            "succeeded" | "completed" => Ok(Some(answer.clone())),
            "failed" | "cancelled" | "canceled" | "expired" => Err(failed(answer, &["/error/message", "/status"])),
            _ => Ok(None),
        })?;
        let address = done.pointer("/content/video_url").and_then(Value::as_str).ok_or_else(|| failed(&done, &[]))?;
        let mut video = self.fetch_video(route, Place::Address(address.into()), auth, Some(job), cancel)?;
        video.duration_seconds = seconds_of(&done["duration"]);
        Ok(one(video))
    }

    fn video_by_wan(&self, route: &ModelRouteConfig, req: &VideoGenRequest, model: &str, cancel: Option<&Cancel>) -> Result<VideoGenResponse, LlmError> {
        let base = dashscope_base(&route.endpoint);
        let auth = ("Authorization", bearer_value(&route.api_key));
        let headers = build_headers(route, Some(auth.clone()), "application/json")?;
        let mut create = headers.clone();
        create.insert(HeaderName::from_static("x-dashscope-async"), HeaderValue::from_static("enable"));

        // Before 2.7 a video had one first frame or a size in pixels.
        let old = ["wanx", "wan2.1", "wan2.2", "wan2.5", "wan2.6"].iter().any(|name| model.contains(name));
        let (mut input, mut parameters) = (json!({ "prompt": req.prompt }), json!({}));
        let frames: Vec<Value> = [("first_frame", &req.reference_image), ("last_frame", &req.last_frame)].into_iter()
            .filter_map(|(kind, image)| Some(json!({ "type": kind, "url": data_uri(image.as_ref()?) }))).collect();
        let has_frames = !frames.is_empty();
        if old {
            if let Some(image) = &req.reference_image { input["img_url"] = json!(data_uri(image)); }
            if let Some(audio) = req.audio { parameters["audio"] = json!(audio); }
        } else if has_frames { input["media"] = json!(frames); }
        if old && !has_frames {
            if let Some(size) = video_size(req, '*') { parameters["size"] = json!(size); }
        } else {
            if let Some(lines) = lines_of(req) { parameters["resolution"] = json!(format!("{}P", lines.min(1080))); }
            if let Some(ratio) = req.aspect_ratio.as_ref().filter(|_| !has_frames) { parameters["ratio"] = json!(ratio); }
        }
        if let Some(seconds) = req.duration_seconds { parameters["duration"] = json!(seconds); }
        let body = json!({ "model": route.model, "input": input, "parameters": parameters });
        let created = self.media_json(&format!("{base}/services/aigc/video-generation/video-synthesis"), &create, Some(&body), cancel)?;
        let job = job_id(&created, &["/output/task_id"])?;
        let done = self.media_job(&format!("{base}/tasks/{job}"), &headers, cancel, |answer| match answer.pointer("/output/task_status").and_then(Value::as_str).unwrap_or_default() {
            "SUCCEEDED" => Ok(Some(answer.clone())),
            "FAILED" | "CANCELED" | "CANCELLED" | "UNKNOWN" => Err(failed(answer, &["/output/message", "/message", "/output/task_status"])),
            _ => Ok(None),
        })?;
        let address = done.pointer("/output/video_url").and_then(Value::as_str).ok_or_else(|| failed(&done, &[]))?;
        let mut video = self.fetch_video(route, Place::Address(address.into()), auth, Some(job), cancel)?;
        video.duration_seconds = req.duration_seconds.map(f64::from);
        video.revised_prompt = done.pointer("/output/actual_prompt").and_then(Value::as_str).map(str::to_owned);
        Ok(one(video))
    }

    fn fetch_video(&self, route: &ModelRouteConfig, place: Place, auth: (&'static str, String), job: Option<String>, cancel: Option<&Cancel>) -> Result<GeneratedVideo, LlmError> {
        let (bytes, mime) = match place {
            Place::Address(address) => self.download_media(route, &address, Some(auth).filter(|(_, key)| !key.is_empty()), MAX_VIDEO_BYTES, cancel)?,
            Place::Base64(data) => (base64_decode(data.trim().rsplit(',').next().unwrap_or_default(), MAX_VIDEO_BYTES).map_err(LlmError::Wire)?, None),
        };
        let mime_type = video_mime(&bytes, mime.as_deref()).ok_or_else(|| LlmError::Wire("the provider sent something that is no video".into()))?;
        Ok(GeneratedVideo { bytes, mime_type: mime_type.into(), duration_seconds: None, width: None, height: None, revised_prompt: None, remote_job_id: job })
    }
}

fn one(video: GeneratedVideo) -> VideoGenResponse { VideoGenResponse { videos: vec![video], text: None } }

fn job_id(answer: &Value, places: &[&str]) -> Result<String, LlmError> {
    let id = places.iter().find_map(|place| match answer.pointer(place)? { Value::String(id) => Some(id.trim().to_owned()), Value::Number(id) => Some(id.to_string()), _ => None });
    id.filter(|id| !id.is_empty()).ok_or_else(|| failed(answer, &["/error/message", "/message"]))
}

/// The reason of the provider, from the first place that has one.
fn failed(answer: &Value, places: &[&str]) -> LlmError {
    let reason = places.iter().find_map(|place| answer.pointer(place)?.as_str()).map(str::trim).filter(|reason| !reason.is_empty());
    LlmError::Wire(reason.map_or_else(|| "the provider made no video and gave no reason".to_owned(), |reason| format!("the provider made no video: {reason}")))
}

fn data_uri(image: &ReferenceImage) -> String { format!("data:{};base64,{}", image.mime_type, base64_encode(&image.bytes)) }

fn seconds_of(value: &Value) -> Option<f64> { value.as_f64().or_else(|| value.as_str()?.trim().trim_end_matches('s').parse().ok()) }

/// Width and height, if the resolution is written like `1280x720`.
fn pixels_of(req: &VideoGenRequest) -> Option<(u32, u32)> {
    let (width, height) = req.resolution.as_deref()?.split_once(['x', '*'])?;
    Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
}

/// The resolution as its lines: 720 of `720p` or `1280x720`.
fn lines_of(req: &VideoGenRequest) -> Option<u32> {
    if let Some((width, height)) = pixels_of(req) { return Some(width.min(height)); }
    let resolution = req.resolution.as_deref()?;
    if resolution == "4k" { return Some(2160); }
    resolution.trim_end_matches('p').parse().ok()
}

fn video_size(req: &VideoGenRequest, by: char) -> Option<String> {
    let (width, height) = pixels_of(req).or_else(|| {
        let high = lines_of(req).is_some_and(|lines| lines >= 1080);
        match (req.aspect_ratio.as_deref(), high) {
            (None, _) if req.resolution.is_none() => None,
            (Some("9:16"), true) => Some((1080, 1920)),
            (Some("9:16"), false) => Some((720, 1280)),
            // Wan makes a square as large as the wide picture.
            (Some("1:1"), true) => Some(if by == '*' { (1440, 1440) } else { (1080, 1080) }),
            (Some("1:1"), false) => Some(if by == '*' { (960, 960) } else { (720, 720) }),
            (_, true) => Some((1920, 1080)),
            (_, false) => Some((1280, 720)),
        }
    })?;
    Some(format!("{width}{by}{height}"))
}

fn gemini_base(endpoint: &str) -> String {
    let base = endpoint.trim().trim_end_matches('/').trim_end_matches("/models");
    match base {
        "" => "https://generativelanguage.googleapis.com/v1beta".into(),
        base if base.ends_with("/v1beta") || base.ends_with("/v1") => base.to_owned(),
        base => format!("{base}/v1beta"),
    }
}

fn dashscope_base(endpoint: &str) -> String {
    let base = endpoint.trim().trim_end_matches('/');
    let base = base.split("/compatible-mode").next().unwrap_or(base).trim_end_matches("/api/v1");
    format!("{base}/api/v1")
}

fn video_mime(bytes: &[u8], said: Option<&str>) -> Option<&'static str> {
    nola_types::media::video_mime(bytes).or_else(|| ["video/mp4", "video/webm", "video/quicktime"].into_iter().find(|mime| said == Some(*mime)))
}
