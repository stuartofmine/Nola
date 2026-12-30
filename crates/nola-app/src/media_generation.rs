// SPDX-License-Identifier: AGPL-3.0-only
//! Pictures and videos made by a model: which connected models can make them, the choices a person
//! has in the settings, and the two tools `generate_image` and `generate_video`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nola_llm::{ImageGenRequest, ReferenceImage, VideoGenRequest};
use nola_store::Store;
use nola_tools::{path_within_workspace, ToolContext, ToolHandler};
use nola_types::{
    new_id, sha256_hex, CapabilityDomain, ContentVersion, ModelCapabilities, ModelProtocol, ModelRouteConfig, ResourceEffect,
    ResourceOperation, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Map, Value};

use crate::config::{self, AppliedConfig};
use crate::json_args::JsonValueExt;
use crate::model_catalog::{made_by, MediaKind};
use crate::tui::i18n::TuiLocale;

const MAX_REFERENCE_IMAGES: usize = 8;
const MAX_REFERENCE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_INLINE_TEXT_CHARS: usize = 2048;

impl MediaKind {
    const ALL: [Self; 2] = [Self::Image, Self::Video];

    fn word(self) -> &'static str { match self { Self::Image => "image", Self::Video => "video" } }

    fn is_made_with(self, capabilities: &ModelCapabilities) -> bool {
        match self { Self::Image => capabilities.image_generation, Self::Video => capabilities.video_generation }
    }

    fn choice(self, config: &AppliedConfig) -> Option<&str> {
        match self { Self::Image => &config.llm.default_image_model, Self::Video => &config.llm.default_video_model }
            .as_deref().map(str::trim).filter(|choice| !choice.is_empty())
    }
}

fn has_endpoint(protocol: ModelProtocol) -> bool {
    matches!(protocol, ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses | ModelProtocol::Gemini)
}

/// The connected models that make `kind`, in the order in which Nola takes them: those the person
/// set up, then those a provider lists besides.
fn models(store: &Store, config: &AppliedConfig, kind: MediaKind) -> Vec<ModelRouteConfig> {
    let (off, models_off) = config::disabled_connections_and_models(store);
    let mut found: Vec<ModelRouteConfig> = Vec::new();
    let mut add = |route: ModelRouteConfig| {
        let (connection, model) = (route.connection_id.clone(), route.model.clone());
        let known = found.iter().any(|other| other.connection_id == connection && other.model == model);
        if has_endpoint(route.protocol) && !off.contains(&connection) && !models_off.contains(&(connection, model)) && !known { found.push(route); }
    };
    for connection in &config.llm.connections {
        for model in &connection.models {
            let route = config.configured_route(connection, &model.id);
            if kind.is_made_with(&route.capabilities) { add(route); }
        }
    }
    for record in store.list_module_records::<Value>("model_connection").unwrap_or_default() {
        let Some(connection) = record.str_non_empty(&["id"]).and_then(|id| config.connection(id)) else { continue };
        for model in record.pointer("/catalog/models").and_then(Value::as_array).into_iter().flatten() {
            let Some(id) = model.str_non_empty(&["model_id", "id"]) else { continue };
            let names: &[&str] = match kind { MediaKind::Image => &["image_generation", "imageGeneration"], MediaKind::Video => &["video_generation", "videoGeneration"] };
            let makes = model.bool_any(names).or_else(|| model.get("execution_capabilities")?.bool_any(names)).unwrap_or_else(|| made_by(id) == Some(kind));
            if makes { add(config.configured_route(connection, id)); }
        }
    }
    found
}

/// The model to use: the one `asked` for, else the choice in the settings, else the first that can.
fn route_for(store: &Store, config: &AppliedConfig, kind: MediaKind, asked: Option<&str>) -> Result<ModelRouteConfig, String> {
    let able = models(store, config, kind);
    let word = kind.word();
    let Some(name) = asked.or_else(|| kind.choice(config)) else {
        return able.into_iter().next().ok_or_else(|| format!("No connected model can make {word}s. Connect one in Settings > Models."));
    };
    let selected = config::resolve_requested_model_selection(store, config, name)
        .or_else(|| config.qualified_model(name).map(|(connection, model)| (connection.id.clone(), model.to_owned())));
    if let Some((connection, model)) = selected {
        let (off, models_off) = config::disabled_connections_and_models(store);
        if off.contains(&connection) || models_off.contains(&(connection.clone(), model.clone())) { return Err(format!("The {word} model '{name}' is turned off.")); }
        if let Some(route) = config.connection(&connection).map(|connection| config.configured_route(connection, &model)) {
            return if has_endpoint(route.protocol) { Ok(route) } else { Err(format!("'{name}' cannot make {word}s.")) };
        }
    }
    // A bare name, as somebody writes it in a chat.
    if let Some(route) = able.iter().find(|route| route.model.eq_ignore_ascii_case(name)) { return Ok(route.clone()); }
    let others: Vec<String> = able.iter().take(8).map(|route| format!("{}:{}", route.connection_id, route.model)).collect();
    Err(if others.is_empty() { format!("The {word} model '{name}' is not connected, and no other connected model can make {word}s.") }
        else { format!("The {word} model '{name}' is not connected. Connected: {}.", others.join(", ")) })
}

/// The settings that name a model which is gone.
pub(crate) fn missing_choices(store: &Store, config: &AppliedConfig) -> Vec<&'static str> {
    [(MediaKind::Image, "default_image_model"), (MediaKind::Video, "default_video_model")].into_iter()
        .filter(|(kind, _)| kind.choice(config).is_some() && route_for(store, config, *kind, None).is_err()).map(|(_, slot)| slot).collect()
}

/// What the settings offer for pictures and for videos. The first option stands for no choice.
pub(crate) fn choices(store: &Store, config: &AppliedConfig, locale: TuiLocale) -> Value {
    let names: std::collections::HashMap<String, String> = store.list_module_records::<Value>("model_connection").unwrap_or_default().iter()
        .filter_map(|record| Some((record.str_non_empty(&["id"])?.to_owned(), record.str_non_empty(&["display_name", "name"])?.to_owned()))).collect();
    let choices = MediaKind::ALL.map(|kind| {
        let able = models(store, config, kind);
        let value = |route: &ModelRouteConfig| format!("{}:{}", route.connection_id, route.model);
        let label = |route: &ModelRouteConfig| format!("{} · {}", route.model.rsplit('/').next().unwrap_or(&route.model), names.get(&route.connection_id).unwrap_or(&route.connection_id));
        let automatic = match able.first() {
            Some(route) => locale.fmt(
                ["Automatic ({0})", "自动（{0}）", "自動（{0}）", "自動（{0}）", "자동 ({0})", "Automatisch ({0})", "Automático ({0})", "Automatique ({0})", "Автоматически ({0})", "Automático ({0})", "تلقائي ({0})", "Automatico ({0})", "स्वचालित ({0})", "Otomatis ({0})"], &[("{0}", &label(route))]),
            None => locale.pick(
                ["No connected model can do this", "已连接的模型都不支持", "已連接的模型都不支援", "接続中のモデルはどれも対応していません", "연결된 모델이 지원하지 않습니다",
                 "Kein verbundenes Modell kann das", "Ningún modelo conectado puede hacerlo", "Aucun modèle connecté ne sait le faire", "Ни одна подключённая модель этого не умеет", "Nenhum modelo conectado pode fazer isso", "لا يمكن لأي نموذج متصل القيام بذلك", "Nessun modello connesso può farlo", "कोई भी कनेक्टेड मॉडल यह नहीं कर सकता", "Tidak ada model terhubung yang dapat melakukan ini"]).to_owned(),
        };
        let mut options = vec![json!({ "value": "", "label": automatic })];
        options.extend(able.iter().map(|route| json!({ "value": value(route), "label": label(route) })));
        // The choice may have been written in another way, and may be gone.
        let mut selected = String::new();
        if let Some(choice) = kind.choice(config) {
            let route = route_for(store, config, kind, None).ok();
            selected = route.as_ref().map_or_else(|| choice.to_owned(), &value);
            if !options.iter().any(|option| option["value"] == selected.as_str()) {
                let name = route.as_ref().map_or_else(|| locale.fmt(
                    ["{0} (unavailable)", "{0}（不可用）", "{0}（無法使用）", "{0}（利用不可）", "{0} (사용할 수 없음)", "{0} (nicht verfügbar)", "{0} (no disponible)", "{0} (indisponible)", "{0} (недоступна)", "{0} (indisponível)", "{0} (غير متاح)", "{0} (non disponibile)", "{0} (अनुपलब्ध)", "{0} (tidak tersedia)"],
                    &[("{0}", choice)]), &label);
                options.push(json!({ "value": selected, "label": name }));
            }
        }
        (kind.word().to_owned(), json!({ "selected": selected, "options": options }))
    });
    Value::Object(Map::from_iter(choices))
}

/// `generate_image` or `generate_video`.
pub struct MediaGenerationTool { kind: MediaKind, store: Arc<Store>, store_dir: Option<PathBuf> }

impl MediaGenerationTool {
    pub fn new(kind: MediaKind, store: Arc<Store>, store_dir: Option<PathBuf>) -> Self { Self { kind, store, store_dir } }

    /// Where a file goes that nobody gave a place.
    fn folder(&self, ctx: &ToolContext) -> PathBuf {
        let base = if ctx.workspace_root.is_dir() { ctx.workspace_root.join(".nola") } else {
            self.store_dir.clone().or_else(|| config::resolve_vault_path_for_store(&self.store).parent().map(Path::to_path_buf)).unwrap_or_else(|| config::default_home_dir().join(".nola"))
        };
        base.join("artifacts").join(format!("{}s", self.kind.word()))
    }

    fn place(&self, ctx: &ToolContext, asked: Option<&str>, id: &str, mime: &str, number: Option<usize>) -> Result<PathBuf, ToolExecutionResult> {
        let ending = nola_types::media::extension(mime).unwrap_or(if self.kind == MediaKind::Image { "png" } else { "mp4" });
        let name = format!("{}-{id}.{ending}", if self.kind == MediaKind::Image { "img" } else { "vid" });
        let Some(asked) = asked else { return Ok(self.folder(ctx).join(name)) };
        let path = ctx.workspace_root.join(asked);
        if !path_within_workspace(&ctx.workspace_root, &path) { return Err(refuse("workspace_escape", format!("output_path '{asked}' is outside the workspace."))); }
        if path.is_dir() || asked.ends_with(['/', '\\']) { return Ok(path.join(name)); }
        let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or(self.kind.word());
        let ending = path.extension().and_then(|ending| ending.to_str()).unwrap_or(ending);
        Ok(path.with_file_name(match number { Some(number) => format!("{stem}-{number}.{ending}"), None => format!("{stem}.{ending}") }))
    }

    /// Write one file and tell what it was before.
    fn save(&self, path: &Path, id: &str, bytes: &[u8], mime: &str) -> Result<(Map<String, Value>, ResourceEffect), ToolExecutionResult> {
        let failed = |e: std::io::Error| refuse("io_error", format!("Could not save '{}': {e}", path.display()));
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder).map_err(failed)?;
        let before = fs::symlink_metadata(path).ok().filter(|meta| meta.is_file()).and_then(|_| fs::read(path).ok()).map(|bytes| ContentVersion::Sha256(sha256_hex(&bytes)));
        let part = folder.join(format!(".nola-{}.part", new_id()));
        if let Err(error) = fs::write(&part, bytes).and_then(|()| fs::rename(&part, path)) {
            let _ = fs::remove_file(&part);
            return Err(failed(error));
        }
        let hash = sha256_hex(bytes);
        let after = ContentVersion::Sha256(hash.clone());
        let uri = format!("file://{}", path.display());
        let (operation, transition) = match before {
            Some(before) => (ResourceOperation::Edit, VersionTransition::Modified { before, after }),
            None => (ResourceOperation::Create, VersionTransition::Created { after }),
        };
        let about = json!({
            "path": path.display().to_string(), "uri": uri, "filename": path.file_name().unwrap_or_default().to_string_lossy(), "mime_type": mime,
            "size_bytes": bytes.len(), "after_size": bytes.len(), "after_sha256": hash, "artifact_id": id,
        });
        let Value::Object(about) = about else { unreachable!() };
        Ok((about, ResourceEffect { uri, operation, transition }))
    }

    /// The files a model made, with what else is known about each, and what it said about them.
    fn make(&self, ctx: &ToolContext, args: &Value, route: &ModelRouteConfig) -> Result<(Vec<Made>, Option<String>), ToolExecutionResult> {
        let word = |name: &str| args.str_non_empty(&[name]).map(str::to_owned);
        let prompt = word("prompt").ok_or_else(|| refuse("invalid_argument", "Missing required non-empty 'prompt' parameter.".into()))?;
        let client = config::shared_llm_client(300).map_err(|e| refuse("llm_client_error", format!("Failed to initialize HTTP client: {e}")))?;
        let failed = |error: nola_llm::LlmError| ToolExecutionResult::err_structured(
            &format!("{}_generation_failed", self.kind.word()), nola_llm::format_user_friendly_llm_error(&error),
            Some(json!({ "model": route.model, "connection_id": route.connection_id })));
        match self.kind {
            MediaKind::Image => {
                let paths: Vec<&str> = args.arr_any(&["reference_paths"]).into_iter().flatten().filter_map(Value::as_str).collect();
                if paths.len() > MAX_REFERENCE_IMAGES { return Err(refuse("invalid_argument", format!("Too many reference images (max {MAX_REFERENCE_IMAGES})."))); }
                let reference_images = paths.into_iter().map(|path| reference(ctx, path)).collect::<Result<_, _>>()?;
                let n = args.u64_any(&["n"]).unwrap_or(1).clamp(1, 4) as u8;
                let answer = client.generate_images_cancellable(route, &ImageGenRequest { prompt, reference_images, size: word("size"), quality: word("quality"), n }, ctx.cancel.clone()).map_err(failed)?;
                let files = answer.images.into_iter().map(|image| Made { bytes: image.bytes, mime: image.mime_type, about: json!({ "revised_prompt": image.revised_prompt.as_deref().map(shorten) }) }).collect();
                Ok((files, answer.text))
            }
            MediaKind::Video => {
                let frame = |name: &str| word(name).map(|path| reference(ctx, &path)).transpose();
                let request = VideoGenRequest {
                    prompt, reference_image: frame("reference_image_path")?, last_frame: frame("last_frame_path")?,
                    duration_seconds: args.u64_any(&["duration_seconds"]).map(|seconds| seconds.clamp(2, 30) as u32),
                    aspect_ratio: word("aspect_ratio"), resolution: word("resolution"), audio: args.bool_any(&["audio"]),
                };
                let answer = client.generate_videos(route, &request, ctx.cancel.as_ref()).map_err(failed)?;
                let files = answer.videos.into_iter().map(|video| Made { bytes: video.bytes, mime: video.mime_type, about: json!({
                    "duration_seconds": video.duration_seconds, "width": video.width, "height": video.height,
                    "revised_prompt": video.revised_prompt.as_deref().map(shorten), "remote_job_id": video.remote_job_id,
                }) }).collect();
                Ok((files, answer.text))
            }
        }
    }

    fn run(&self, ctx: &ToolContext, args: &Value) -> Result<ToolExecutionResult, ToolExecutionResult> {
        let word = self.kind.word();
        let applied = config::load_active_config(&self.store);
        let mut route = route_for(&self.store, &applied, self.kind, args.str_non_empty(&["model"])).map_err(|reason| refuse(&format!("no_{word}_model_configured"), reason))?;
        let _ = config::ensure_fresh_route_credentials(&self.store, &mut route);
        if !ctx.network_allowed && !nola_llm::is_loopback_url(&route.endpoint) {
            return Err(refuse("network_disabled", format!("Network access is disabled for this session; cannot reach the {word} model.")));
        }
        let (files, text) = self.make(ctx, args, &route)?;
        let (count, asked) = (files.len(), args.str_non_empty(&["output_path"]));
        let (mut items, mut effects, mut names) = (Vec::new(), Vec::new(), Vec::new());
        for (index, file) in files.into_iter().enumerate() {
            let id = new_id();
            let path = self.place(ctx, asked, &id, &file.mime, (count > 1).then_some(index + 1))?;
            let (mut item, effect) = self.save(&path, &id, &file.bytes, &file.mime)?;
            item.extend(file.about.as_object().cloned().into_iter().flatten().filter(|(_, value)| !value.is_null()));
            names.push(item["filename"].as_str().unwrap_or_default().to_owned());
            items.push(Value::Object(item));
            effects.push(effect);
        }
        let plural = if count == 1 { "" } else { "s" };
        let mut data = json!({ "model": route.model, "connection_id": route.connection_id, "count": count, format!("{word}s"): items });
        if let Some(text) = text.as_deref().map(shorten).filter(|text| !text.is_empty()) { data["text"] = json!(text); }
        Ok(ToolExecutionResult::ok_structured(data, format!("Generated {count} {word}{plural} ({})", names.join(", "))).with_effects(effects))
    }
}

struct Made { bytes: Vec<u8>, mime: String, about: Value }

fn refuse(code: &str, reason: String) -> ToolExecutionResult { ToolExecutionResult::err_structured(code, reason, None) }

fn shorten(text: &str) -> String { text.trim().chars().take(MAX_INLINE_TEXT_CHARS).collect() }

/// A picture of the workspace that the model shall start from.
fn reference(ctx: &ToolContext, raw: &str) -> Result<ReferenceImage, ToolExecutionResult> {
    let path = ctx.workspace_root.join(raw.trim());
    if !path_within_workspace(&ctx.workspace_root, &path) { return Err(refuse("workspace_escape", format!("Reference image '{raw}' is outside the workspace."))); }
    let unreadable = |e: std::io::Error| refuse("reference_image_not_found", format!("Could not read the reference image '{raw}': {e}"));
    let path = fs::canonicalize(&path).map_err(unreadable)?;
    let mut bytes = Vec::new();
    let is_file = fs::metadata(&path).map_err(unreadable)?.is_file();
    if is_file { fs::File::open(&path).and_then(|file| file.take(MAX_REFERENCE_BYTES + 1).read_to_end(&mut bytes)).map_err(unreadable)?; }
    if bytes.is_empty() || bytes.len() as u64 > MAX_REFERENCE_BYTES { return Err(refuse("invalid_argument", format!("Reference image '{raw}' must be a file with at most {} MiB.", MAX_REFERENCE_BYTES / 1024 / 1024))); }
    let mime = nola_types::media::image_mime(&bytes).ok_or_else(|| refuse("invalid_argument", format!("Reference image '{raw}' is no PNG, JPEG, WebP or GIF.")))?;
    Ok(ReferenceImage { bytes, mime_type: mime.into(), filename: path.file_name().unwrap_or_default().to_string_lossy().into_owned() })
}

impl ToolHandler for MediaGenerationTool {
    fn spec(&self) -> ToolSpec {
        const MODEL: &str = "Only if the user names a model: its id or 'connection:model'. Left out, the model chosen in the settings is used.";
        let (name, description, properties) = match self.kind {
            MediaKind::Image => ("generate_image", "Generate an image from a text prompt, or edit images of the workspace. Saves the result as a file and returns its path and metadata.", json!({
                "prompt": { "type": "string", "description": "Detailed text description of the image to generate or the edit to apply." },
                "reference_paths": { "type": "array", "items": { "type": "string" }, "description": "Images of the workspace to edit or to start from." },
                "size": { "type": "string", "description": "Dimensions or aspect ratio (e.g. '1024x1024', '1536x1024', '1:1', '16:9', '9:16')." },
                "quality": { "type": "string", "enum": ["low", "medium", "high", "auto"] },
                "n": { "type": "integer", "minimum": 1, "maximum": 4, "default": 1, "description": "Number of images." },
                "model": { "type": "string", "description": MODEL },
                "output_path": { "type": "string", "description": "Relative path in the workspace to save to." },
            })),
            MediaKind::Video => ("generate_video", "Generate a short video from a text prompt, optionally from a first and a last frame. Takes a few minutes. Saves the result as a file and returns its path and metadata.", json!({
                "prompt": { "type": "string", "description": "Detailed description of the scene, motion, camera movement, lighting, sound and style." },
                "reference_image_path": { "type": "string", "description": "Image of the workspace to use as the first frame." },
                "last_frame_path": { "type": "string", "description": "Image of the workspace to use as the last frame. Needs a first frame, and a model that can do it." },
                "duration_seconds": { "type": "integer", "minimum": 2, "maximum": 30, "description": "Length in seconds. Most models make 4 to 15." },
                "aspect_ratio": { "type": "string", "enum": ["16:9", "9:16", "1:1"] },
                "resolution": { "type": "string", "description": "'720p', '1080p' or '1280x720'." },
                "audio": { "type": "boolean", "description": "Whether to make sound, if the model lets one choose." },
                "model": { "type": "string", "description": MODEL },
                "output_path": { "type": "string", "description": "Relative path in the workspace to save to (e.g. 'videos/demo.mp4')." },
            })),
        };
        ToolSpec {
            schema: ToolSchema { name: name.into(), description: description.into(), parameters: json!({ "type": "object", "properties": properties, "required": ["prompt"], "additionalProperties": false }) },
            tier: ToolTier::Core, domain: CapabilityDomain::Network, read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult { self.run(ctx, &args).unwrap_or_else(|refusal| refusal) }
}
