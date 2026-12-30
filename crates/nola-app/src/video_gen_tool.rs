// SPDX-License-Identifier: AGPL-3.0-only
//! Built-in `generate_video` tool: submits async video generation jobs via the
//! configured video model route (OpenAI Sora, Google Gemini Veo, Volcengine Ark
//! Seedance, Alibaba DashScope Wan, or OpenAI-compatible video gateways), polls
//! cooperatively with cancellation, saves MP4/WebM/MOV artifacts atomically,
//! and emits `ResourceEffect`s so every client renders an inline video player.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use nola_llm::{ReferenceImage, VideoGenRequest};
use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{
    CapabilityDomain, ContentVersion, ModelProtocol, ModelRouteConfig, ResourceEffect,
    ResourceOperation, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
    new_id, sha256_hex,
};
use serde_json::{json, Value};

use crate::config::{
    ensure_fresh_route_credentials, load_active_config, resolve_requested_model_selection,
    shared_llm_client, AppliedConfig,
};
use crate::model_catalog::is_video_generation_model_id;

const MAX_REFERENCE_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_INLINE_TEXT_CHARS: usize = 2048;

pub struct VideoGenerationTool {
    store: Arc<Store>,
    store_dir: Option<PathBuf>,
}

impl VideoGenerationTool {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store, store_dir: None }
    }

    pub fn with_store_dir(mut self, store_dir: PathBuf) -> Self {
        self.store_dir = Some(store_dir);
        self
    }

    fn fallback_artifacts_dir(&self) -> PathBuf {
        if let Some(ref dir) = self.store_dir {
            return dir.join("artifacts").join("videos");
        }
        if let Some(dir) = crate::config::resolve_vault_path_for_store(&self.store).parent() {
            return dir.join("artifacts").join("videos");
        }
        crate::config::default_home_dir()
            .join(".nola")
            .join("artifacts")
            .join("videos")
    }
}

impl ToolHandler for VideoGenerationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "generate_video".into(),
                description: "Generate a short video clip from a text prompt (and optional reference first-frame / last-frame images) using the configured video generation model (OpenAI Sora, Google Gemini Veo, Volcengine Ark Seedance, Alibaba DashScope Wan, or compatible video API). Saves the generated MP4/WebM video to the workspace or artifacts folder and returns its file path and metadata.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "prompt": {
                            "type": "string",
                            "description": "Detailed description of the scene, motion, camera movement, lighting, and style to generate."
                        },
                        "reference_image_path": {
                            "type": "string",
                            "description": "Optional workspace image path to use as the starting/first frame (image-to-video)."
                        },
                        "last_frame_path": {
                            "type": "string",
                            "description": "Optional workspace image path to use as the ending/last frame (supported by Veo / Seedance)."
                        },
                        "duration_seconds": {
                            "type": "integer",
                            "minimum": 2,
                            "maximum": 20,
                            "description": "Target clip duration in seconds (e.g. 4, 5, 8, 10)."
                        },
                        "aspect_ratio": {
                            "type": "string",
                            "enum": ["16:9", "9:16", "1:1"],
                            "description": "Output aspect ratio (default provider standard, typically 16:9)."
                        },
                        "resolution": {
                            "type": "string",
                            "description": "Optional output resolution such as '720p', '1080p', or '1280x720'."
                        },
                        "audio": {
                            "type": "boolean",
                            "description": "Whether to synthesize matching audio when supported by the provider."
                        },
                        "model": {
                            "type": "string",
                            "description": "Optional video model override (e.g. 'sora-2', 'veo-3.0-generate-001', 'doubao-seedance-1-0-pro', 'wan2.1-t2v-turbo', or 'connection_id:model'). Defaults to chat.default_video_model or the first configured video-capable model."
                        },
                        "output_path": {
                            "type": "string",
                            "description": "Optional relative file path inside the workspace where the video should be saved (e.g. 'videos/demo.mp4')."
                        }
                    },
                    "required": ["prompt"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Network,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let prompt = match args.get("prompt").and_then(Value::as_str).map(str::trim) {
            Some(p) if !p.is_empty() => p,
            _ => {
                return ToolExecutionResult::err_structured(
                    "invalid_arguments",
                    "generate_video requires a non-empty 'prompt' string.",
                    None,
                );
            }
        };

        let duration_seconds = args
            .get("duration_seconds")
            .and_then(Value::as_u64)
            .map(|v| v.clamp(2, 20) as u32);
        let aspect_ratio = args
            .get("aspect_ratio")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let resolution = args
            .get("resolution")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let audio = args.get("audio").and_then(Value::as_bool);
        let model_override = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let output_path = args
            .get("output_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let cfg = load_active_config(&self.store);
        let mut route = match resolve_video_model_route(&self.store, &cfg, model_override) {
            Ok(r) => r,
            Err(msg) => {
                return ToolExecutionResult::err_structured("no_video_model_configured", msg, None);
            }
        };
        let _ = ensure_fresh_route_credentials(&self.store, &mut route);

        if !ctx.network_allowed && !nola_llm::is_loopback_url(&route.endpoint) {
            return ToolExecutionResult::err_structured(
                "network_disabled",
                "Network access is disabled for this session; cannot call remote video generation endpoint.",
                None,
            );
        }

        let reference_image = match load_optional_frame(ctx, args.get("reference_image_path").and_then(Value::as_str)) {
            Ok(img) => img,
            Err(err) => return err,
        };
        let last_frame = match load_optional_frame(ctx, args.get("last_frame_path").and_then(Value::as_str)) {
            Ok(img) => img,
            Err(err) => return err,
        };

        let client = match shared_llm_client(300) {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "llm_client_error",
                    format!("Failed to initialize HTTP client: {e}"),
                    None,
                );
            }
        };

        let req = VideoGenRequest {
            prompt: prompt.to_string(),
            reference_image,
            last_frame,
            duration_seconds,
            aspect_ratio,
            resolution,
            audio,
        };

        let cancel = ctx.cancel.clone().unwrap_or_else(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let resp = match client.generate_videos_cancellable(&route, &req, cancel) {
            Ok(r) => r,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "video_generation_failed",
                    nola_llm::format_user_friendly_llm_error(&e),
                    Some(json!({
                        "model": route.model,
                        "connection_id": route.connection_id,
                    })),
                );
            }
        };

        let mut saved_videos = Vec::with_capacity(resp.videos.len());
        let mut effects = Vec::with_capacity(resp.videos.len());
        let mut filenames = Vec::with_capacity(resp.videos.len());
        let total = resp.videos.len();

        for (idx, vid) in resp.videos.into_iter().enumerate() {
            let ext = extension_for_video_mime(&vid.mime_type);
            let artifact_id = new_id();
            let target_path = match resolve_output_path(
                ctx,
                &self.fallback_artifacts_dir(),
                output_path,
                &artifact_id,
                ext,
                idx,
                total,
            ) {
                Ok(p) => p,
                Err(err) => return err,
            };

            if let Some(parent) = target_path.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return ToolExecutionResult::err_structured(
                        "io_error",
                        format!("Failed to create output directory '{}': {e}", parent.display()),
                        None,
                    );
                }
            }

            let before_sha256 = read_existing_sha256(&target_path);
            if let Err(e) = write_bytes_atomic(&target_path, &vid.bytes) {
                return ToolExecutionResult::err_structured(
                    "io_error",
                    format!("Failed to save generated video '{}': {e}", target_path.display()),
                    None,
                );
            }

            let after_sha256 = sha256_hex(&vid.bytes);
            let after_size = vid.bytes.len() as u64;
            let uri = format!("file://{}", target_path.display());
            let filename = target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("video.mp4")
                .to_string();

            let (operation, transition) = match before_sha256 {
                Some(before) => (
                    ResourceOperation::Edit,
                    VersionTransition::Modified {
                        before: ContentVersion::Sha256(before),
                        after: ContentVersion::Sha256(after_sha256.clone()),
                    },
                ),
                None => (
                    ResourceOperation::Create,
                    VersionTransition::Created {
                        after: ContentVersion::Sha256(after_sha256.clone()),
                    },
                ),
            };
            effects.push(ResourceEffect {
                uri: uri.clone(),
                operation,
                transition,
            });

            filenames.push(filename.clone());
            let mut item = serde_json::Map::from_iter([
                ("path".into(), json!(target_path.display().to_string())),
                ("uri".into(), json!(uri)),
                ("filename".into(), json!(filename)),
                ("mime_type".into(), json!(vid.mime_type)),
                ("size_bytes".into(), json!(after_size)),
                ("after_size".into(), json!(after_size)),
                ("after_sha256".into(), json!(after_sha256)),
                ("artifact_id".into(), json!(artifact_id)),
            ]);
            if let Some(dur) = vid.duration_seconds { item.insert("duration_seconds".into(), json!(dur)); }
            if let Some(w) = vid.width { item.insert("width".into(), json!(w)); }
            if let Some(h) = vid.height { item.insert("height".into(), json!(h)); }
            if let Some(rp) = vid.revised_prompt.as_deref().map(truncate_inline_text).filter(|s| !s.is_empty()) {
                item.insert("revised_prompt".into(), json!(rp));
            }
            if let Some(jid) = vid.remote_job_id { item.insert("remote_job_id".into(), json!(jid)); }
            saved_videos.push(Value::Object(item));
        }

        let count = saved_videos.len();
        let ui_summary = format!(
            "Generated {count} video{} ({})",
            if count == 1 { "" } else { "s" },
            filenames.join(", ")
        );
        let mut model_data = serde_json::Map::from_iter([
            ("model".into(), json!(route.model)),
            ("connection_id".into(), json!(route.connection_id)),
            ("count".into(), json!(count)),
            ("videos".into(), Value::Array(saved_videos)),
        ]);
        if let Some(text) = resp.text.as_deref().map(truncate_inline_text).filter(|s| !s.is_empty()) {
            model_data.insert("text".into(), json!(text));
        }
        ToolExecutionResult::ok_structured(Value::Object(model_data), ui_summary).with_effects(effects)
    }
}

/// Resolve a video-generation `ModelRouteConfig`:
/// 1. Explicit `model_override`
/// 2. `cfg.llm.default_video_model`
/// 3. First enabled connection/model with `capabilities.video_generation == true`
/// 4. First enabled discovered catalog entry flagged `video_generation`
pub fn resolve_video_model_route(
    store: &Store,
    cfg: &AppliedConfig,
    model_override: Option<&str>,
) -> Result<ModelRouteConfig, String> {
    if let Some(spec) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_explicit_video_spec(store, cfg, spec);
    }
    if let Some(default_spec) = cfg.llm.default_video_model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_explicit_video_spec(store, cfg, default_spec);
    }

    let disabled_connections = disabled_connection_ids(store);
    for conn in &cfg.llm.connections {
        if disabled_connections.contains(&conn.id) || !protocol_supports_video_gen(conn.model_protocol()) {
            continue;
        }
        for model in &conn.models {
            let route = cfg.configured_route(conn, &model.id);
            if route.capabilities.video_generation {
                return Ok(route);
            }
        }
    }

    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        for rec in records {
            if is_connection_record_disabled(&rec) { continue; }
            let Some(cid) = rec.get("id").or_else(|| rec.pointer("/connection/id")).and_then(Value::as_str) else { continue };
            let Some(conn) = cfg.connection(cid) else { continue };
            if !protocol_supports_video_gen(conn.model_protocol()) { continue; }
            if let Some(models) = rec.pointer("/catalog/models").and_then(Value::as_array) {
                for m in models {
                    let Some(mid) = m.get("model_id").or_else(|| m.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                    let flagged = m.get("video_generation").or_else(|| m.get("videoGeneration"))
                        .or_else(|| m.pointer("/execution_capabilities/videoGeneration"))
                        .or_else(|| m.pointer("/execution_capabilities/video_generation"))
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| is_video_generation_model_id(mid));
                    if flagged {
                        return Ok(cfg.configured_route(conn, mid));
                    }
                }
            }
        }
    }

    Err(
        "No video generation model is configured. Add a video-capable model (such as `sora-2`, `veo-3.0-generate-001`, `doubao-seedance-1-0-pro`, or `wan2.1-t2v-turbo`) to an OpenAI, Gemini, Volcengine Ark, or DashScope connection, or set `chat.default_video_model` in Settings."
            .to_string(),
    )
}

fn disabled_connection_ids(store: &Store) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        for rec in records {
            if is_connection_record_disabled(&rec) {
                if let Some(cid) = rec.get("id").or_else(|| rec.pointer("/connection/id")).and_then(Value::as_str) {
                    out.insert(cid.to_string());
                }
            }
        }
    }
    out
}

fn is_connection_record_disabled(rec: &Value) -> bool {
    rec.get("enabled")
        .or_else(|| rec.pointer("/connection/enabled"))
        .and_then(Value::as_bool)
        == Some(false)
}

fn preferred_protocol_for_video_model(spec: &str) -> Option<&'static str> {
    let lower = spec.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    let base = base.strip_prefix("models/").unwrap_or(base);
    if base.starts_with("veo") {
        Some("gemini")
    } else if base.starts_with("sora") || base.contains("seedance") || base.starts_with("wan") {
        Some("openai")
    } else {
        None
    }
}

fn resolve_explicit_video_spec(
    store: &Store,
    cfg: &AppliedConfig,
    spec: &str,
) -> Result<ModelRouteConfig, String> {
    let disabled = disabled_connection_ids(store);
    if let Some((cid, mid)) = resolve_requested_model_selection(store, cfg, spec) {
        if !disabled.contains(&cid) {
            if let Ok(route) = cfg.selected_route(Some(&cid), Some(&mid)) {
                if !protocol_supports_video_gen(route.protocol) {
                    return Err(format!("Selected model '{spec}' uses protocol '{}' which does not support video generation.", route.protocol.as_str()));
                }
                return Ok(route);
            }
            if let Some(conn) = cfg.connection(&cid).filter(|c| protocol_supports_video_gen(c.model_protocol())) {
                return Ok(cfg.configured_route(conn, &mid));
            }
        }
    }
    // Support qualified `conn_id:model_id` even when `model_id` is in discovered catalog only.
    for (idx, _) in spec.rmatch_indices(':') {
        let cid = spec[..idx].trim();
        let mid = spec[idx + 1..].trim();
        if !cid.is_empty() && !mid.is_empty() && !disabled.contains(cid) {
            if let Some(conn) = cfg.connection(cid) {
                if !protocol_supports_video_gen(conn.model_protocol()) {
                    return Err(format!("Selected model '{spec}' uses protocol '{}' which does not support video generation.", conn.model_protocol().as_str()));
                }
                return Ok(cfg.configured_route(conn, mid));
            }
        }
    }
    if let Some((conn, mid)) = cfg.model_selection(spec) {
        if !disabled.contains(&conn.id) {
            let route = cfg.configured_route(conn, mid);
            if !protocol_supports_video_gen(route.protocol) {
                return Err(format!("Selected model '{spec}' uses protocol '{}' which does not support video generation.", route.protocol.as_str()));
            }
            return Ok(route);
        }
    }

    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        let spec_lower = spec.trim().to_ascii_lowercase();
        for rec in &records {
            if is_connection_record_disabled(rec) { continue; }
            let Some(cid) = rec.get("id").or_else(|| rec.pointer("/connection/id")).and_then(Value::as_str) else { continue };
            let Some(conn) = cfg.connection(cid) else { continue };
            if !protocol_supports_video_gen(conn.model_protocol()) { continue; }
            if let Some(models) = rec.pointer("/catalog/models").and_then(Value::as_array) {
                for m in models {
                    let Some(mid) = m.get("model_id").or_else(|| m.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                    if mid.eq_ignore_ascii_case(&spec_lower) {
                        return Ok(cfg.configured_route(conn, mid));
                    }
                }
            }
        }
    }

    let enabled_conns = cfg.llm.connections.iter().filter(|c| !disabled.contains(&c.id) && protocol_supports_video_gen(c.model_protocol()));
    if let Some(aff) = preferred_protocol_for_video_model(spec) {
        if let Some(conn) = enabled_conns.clone().find(|c| match aff {
            "gemini" => matches!(c.model_protocol(), ModelProtocol::Gemini),
            "openai" => matches!(c.model_protocol(), ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses),
            _ => true,
        }) {
            return Ok(cfg.configured_route(conn, spec));
        }
        return Err(format!("Could not resolve video generation model '{spec}': no enabled {aff} connection is configured."));
    }
    if let Some(conn) = enabled_conns.into_iter().next() {
        return Ok(cfg.configured_route(conn, spec));
    }
    Err(format!("Could not resolve video generation model '{spec}'. Configure an OpenAI, Gemini, Volcengine Ark, or DashScope connection first."))
}

fn protocol_supports_video_gen(protocol: ModelProtocol) -> bool {
    matches!(protocol, ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses | ModelProtocol::Gemini)
}

fn load_optional_frame(ctx: &ToolContext, raw_opt: Option<&str>) -> Result<Option<ReferenceImage>, ToolExecutionResult> {
    let Some(raw) = raw_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let ws_canon = fs::canonicalize(&ctx.workspace_root).map_err(|e| {
        ToolExecutionResult::err_structured("workspace_unavailable", format!("Cannot resolve workspace root: {e}"), None)
    })?;
    let p = Path::new(raw);
    let candidate = if p.is_absolute() { p.to_path_buf() } else { ctx.workspace_root.join(p) };
    let sym_meta = fs::symlink_metadata(&candidate).map_err(|e| {
        ToolExecutionResult::err_structured("reference_not_found", format!("Reference image '{raw}' not found: {e}"), None)
    })?;
    if !sym_meta.file_type().is_file() && !sym_meta.file_type().is_symlink() {
        return Err(ToolExecutionResult::err_structured("invalid_reference", format!("Reference image '{raw}' is not a regular file."), None));
    }
    let canon = fs::canonicalize(&candidate).map_err(|e| {
        ToolExecutionResult::err_structured("reference_not_found", format!("Cannot resolve reference image '{raw}': {e}"), None)
    })?;
    if !canon.starts_with(&ws_canon) {
        return Err(ToolExecutionResult::err_structured("workspace_escape", format!("Reference image '{raw}' resolves outside the active workspace."), None));
    }
    let meta = fs::metadata(&canon).map_err(|e| {
        ToolExecutionResult::err_structured("io_error", format!("Cannot stat reference image '{raw}': {e}"), None)
    })?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > MAX_REFERENCE_IMAGE_BYTES {
        return Err(ToolExecutionResult::err_structured("invalid_reference", format!("Reference image '{raw}' must be a non-empty regular file <= 20 MiB."), None));
    }
    let bytes = fs::read(&canon).map_err(|e| {
        ToolExecutionResult::err_structured("io_error", format!("Cannot read reference image '{raw}': {e}"), None)
    })?;
    let mime_type = sniff_image_mime(&bytes).ok_or_else(|| {
        ToolExecutionResult::err_structured("unsupported_image_format", format!("Reference image '{raw}' is not a supported PNG/JPEG/WebP/GIF image."), None)
    })?;
    let filename = canon.file_name().and_then(|s| s.to_str()).unwrap_or("frame.png").to_string();
    Ok(Some(ReferenceImage { bytes, mime_type: mime_type.into(), filename }))
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("image/png"); }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) { return Some("image/jpeg"); }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" { return Some("image/webp"); }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") { return Some("image/gif"); }
    None
}

fn extension_for_video_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        _ => "mp4",
    }
}

fn resolve_output_path(
    ctx: &ToolContext,
    fallback_dir: &Path,
    requested: Option<&str>,
    artifact_id: &str,
    ext: &str,
    idx: usize,
    total: usize,
) -> Result<PathBuf, ToolExecutionResult> {
    if let Some(raw) = requested {
        let p = Path::new(raw);
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(ToolExecutionResult::err_structured("workspace_escape", "output_path cannot contain '..' segments.", None));
        }
        let ws_canon = fs::canonicalize(&ctx.workspace_root).map_err(|e| {
            ToolExecutionResult::err_structured("workspace_unavailable", format!("Cannot resolve workspace root: {e}"), None)
        })?;
        let candidate = if p.is_absolute() { p.to_path_buf() } else { ws_canon.join(p) };
        let with_ext = if candidate.extension().is_none() { candidate.with_extension(ext) } else { candidate };
        let final_path = if total > 1 {
            let stem = with_ext.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
            let e = with_ext.extension().and_then(|s| s.to_str()).unwrap_or(ext);
            with_ext.with_file_name(format!("{stem}-{}.{e}", idx + 1))
        } else {
            with_ext
        };
        if !final_path.starts_with(&ws_canon) {
            return Err(ToolExecutionResult::err_structured("workspace_escape", "output_path must stay inside the active workspace.", None));
        }
        return Ok(final_path);
    }

    let base_dir = if ctx.workspace_root.is_dir() {
        ctx.workspace_root.join(".nola").join("artifacts").join("videos")
    } else {
        fallback_dir.to_path_buf()
    };
    Ok(base_dir.join(format!("vid-{artifact_id}.{ext}")))
}

fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".nola-vid-{}.tmp", new_id()));
    let write_res = fs::write(&tmp, bytes);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn read_existing_sha256(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() { return None; }
    fs::read(path).ok().map(|b| sha256_hex(&b))
}

fn truncate_inline_text(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= MAX_INLINE_TEXT_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(MAX_INLINE_TEXT_CHARS).collect();
    out.push('…');
    out
}
