// SPDX-License-Identifier: AGPL-3.0-only
//! Core `generate_image` tool handler supporting text-to-image generation and
//! image-to-image editing via OpenAI-compatible and Google Gemini routes.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nola_llm::{ImageGenRequest, ReferenceImage};
use nola_store::Store;
use nola_tools::{path_within_workspace, ToolContext, ToolHandler};
use nola_types::{
    new_id, CapabilityDomain, ContentVersion, ModelProtocol, ModelRouteConfig, ResourceEffect,
    ResourceOperation, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::{
    default_home_dir, ensure_fresh_route_credentials, load_active_config,
    resolve_requested_model_selection, resolve_vault_path_for_store, shared_llm_client,
    AppliedConfig,
};
use crate::model_catalog::is_image_generation_model_id;

const MAX_REFERENCE_IMAGES: usize = 8;
const MAX_REFERENCE_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// Built-in image generation tool backed by the active Nola `Store` and `LlmClient`.
pub struct ImageGenerationTool {
    store: Arc<Store>,
    store_dir: Option<PathBuf>,
}

impl ImageGenerationTool {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            store_dir: None,
        }
    }

    pub fn with_store_dir(mut self, dir: PathBuf) -> Self {
        self.store_dir = Some(dir);
        self
    }

    fn fallback_artifacts_dir(&self) -> PathBuf {
        if let Some(dir) = &self.store_dir {
            return dir.join("artifacts").join("images");
        }
        resolve_vault_path_for_store(&self.store)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| default_home_dir().join(".nola"))
            .join("artifacts")
            .join("images")
    }
}

impl ToolHandler for ImageGenerationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "generate_image".to_string(),
                description: "Generate or edit images using a configured image-generation model (OpenAI GPT Image / DALL-E, Google Imagen, or Gemini native image models). Saves images to disk and returns their paths, URIs, and metadata.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "prompt": {
                            "type": "string",
                            "description": "Detailed text description of the image to generate or the edit to apply."
                        },
                        "reference_paths": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional workspace-relative or absolute paths to reference image files for image-to-image editing."
                        },
                        "size": {
                            "type": "string",
                            "description": "Optional output dimensions or aspect ratio (e.g. '1024x1024', '1536x1024', '1024x1536', '1:1', '16:9', '9:16')."
                        },
                        "quality": {
                            "type": "string",
                            "enum": ["low", "medium", "high", "auto"],
                            "description": "Optional quality level for models that support quality control."
                        },
                        "n": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 4,
                            "default": 1,
                            "description": "Number of images to generate (1 to 4)."
                        },
                        "model": {
                            "type": "string",
                            "description": "Optional image model override (model ID, profile ID, or 'connection:model')."
                        },
                        "output_path": {
                            "type": "string",
                            "description": "Optional relative file path inside the workspace where the generated image should be saved."
                        }
                    },
                    "required": ["prompt"],
                    "additionalProperties": false
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Network,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if prompt.is_empty() {
            return ToolExecutionResult::err_structured(
                "invalid_argument",
                "Missing required non-empty 'prompt' parameter.",
                None,
            );
        }

        let size = args
            .get("size")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let quality = args
            .get("quality")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if let Some(q) = quality.as_deref() {
            if !matches!(q, "low" | "medium" | "high" | "auto") {
                return ToolExecutionResult::err_structured(
                    "invalid_argument",
                    format!("Unsupported quality '{q}'. Expected one of: low, medium, high, auto."),
                    None,
                );
            }
        }
        let n = args
            .get("n")
            .and_then(Value::as_u64)
            .map(|v| v.clamp(1, 4) as u8)
            .unwrap_or(1);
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
        let mut route = match resolve_image_model_route(&self.store, &cfg, model_override) {
            Ok(r) => r,
            Err(msg) => {
                return ToolExecutionResult::err_structured("no_image_model_configured", msg, None);
            }
        };
        let _ = ensure_fresh_route_credentials(&self.store, &mut route);

        if !ctx.network_allowed && !nola_llm::is_loopback_url(&route.endpoint) {
            return ToolExecutionResult::err_structured(
                "network_disabled",
                "Network access is disabled for this session; cannot call remote image generation endpoint.",
                None,
            );
        }

        let reference_images = match load_reference_images(ctx, &args) {
            Ok(imgs) => imgs,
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

        let req = ImageGenRequest {
            prompt: prompt.to_string(),
            reference_images,
            size,
            quality,
            n,
        };

        let resp = match client.generate_images_cancellable(&route, &req, ctx.cancel.clone()) {
            Ok(r) => r,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "image_generation_failed",
                    nola_llm::format_user_friendly_llm_error(&e),
                    Some(json!({
                        "model": route.model,
                        "connection_id": route.connection_id,
                    })),
                );
            }
        };

        let mut saved_images = Vec::with_capacity(resp.images.len());
        let mut effects = Vec::with_capacity(resp.images.len());
        let mut filenames = Vec::with_capacity(resp.images.len());
        let total = resp.images.len();

        for (idx, img) in resp.images.into_iter().enumerate() {
            let ext = extension_for_mime(&img.mime_type);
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
            if let Err(e) = write_bytes_atomic(&target_path, &img.bytes) {
                return ToolExecutionResult::err_structured(
                    "io_error",
                    format!("Failed to save generated image '{}': {e}", target_path.display()),
                    None,
                );
            }

            let after_sha256 = sha256_hex(&img.bytes);
            let after_size = img.bytes.len() as u64;
            let uri = format!("file://{}", target_path.display());
            let filename = target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image.png")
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
                ("mime_type".into(), json!(img.mime_type)),
                ("size_bytes".into(), json!(after_size)),
                ("after_size".into(), json!(after_size)),
                ("after_sha256".into(), json!(after_sha256)),
                ("artifact_id".into(), json!(artifact_id)),
            ]);
            if let Some(rp) = img.revised_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let bounded: String = rp.chars().take(2048).collect();
                item.insert("revised_prompt".into(), json!(bounded));
            }
            saved_images.push(Value::Object(item));
        }

        let count = saved_images.len();
        let ui_summary = format!(
            "Generated {count} image{} ({})",
            if count == 1 { "" } else { "s" },
            filenames.join(", ")
        );
        let mut model_data = serde_json::Map::from_iter([
            ("model".into(), json!(route.model)),
            ("connection_id".into(), json!(route.connection_id)),
            ("count".into(), json!(count)),
            ("images".into(), Value::Array(saved_images)),
        ]);
        if let Some(text) = resp.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let bounded: String = text.chars().take(2048).collect();
            model_data.insert("text".into(), json!(bounded));
        }

        ToolExecutionResult::ok_structured(Value::Object(model_data), ui_summary).with_effects(effects)
    }
}

/// Resolve an image-generation `ModelRouteConfig` following the priority chain:
/// 1. Explicit `model_override` argument
/// 2. `cfg.llm.default_image_model`
/// 3. First configured connection/model with `capabilities.image_generation == true`
pub fn resolve_image_model_route(
    store: &Store,
    cfg: &AppliedConfig,
    model_override: Option<&str>,
) -> Result<ModelRouteConfig, String> {
    if let Some(spec) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_explicit_image_spec(store, cfg, spec);
    }

    if let Some(default_spec) = cfg
        .llm
        .default_image_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return resolve_explicit_image_spec(store, cfg, default_spec);
    }

    let mut disabled_conns: HashSet<String> = HashSet::new();
    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        for rec in &records {
            if is_connection_record_disabled(rec) {
                if let Some(cid) = rec.get("id").or_else(|| rec.pointer("/connection/id")).and_then(Value::as_str) {
                    disabled_conns.insert(cid.to_string());
                }
            }
        }
    }

    for conn in &cfg.llm.connections {
        if disabled_conns.contains(&conn.id) || !protocol_supports_image_gen(conn.model_protocol()) {
            continue;
        }
        for model in &conn.models {
            let route = cfg.configured_route(conn, &model.id);
            if route.capabilities.image_generation {
                return Ok(route);
            }
        }
    }

    // Also inspect discovered provider catalogs stored under `model_connection` for configured routes.
    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        for rec in records {
            if is_connection_record_disabled(&rec) {
                continue;
            }
            let Some(cid) = rec
                .get("id")
                .or_else(|| rec.pointer("/connection/id"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Some(conn) = cfg.connection(cid) else {
                continue;
            };
            if !protocol_supports_image_gen(conn.model_protocol()) {
                continue;
            }
            if let Some(models) = rec.pointer("/catalog/models").and_then(Value::as_array) {
                for m in models {
                    let Some(mid) = m
                        .get("model_id")
                        .or_else(|| m.get("id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let flagged = m
                        .get("image_generation")
                        .or_else(|| m.get("imageGeneration"))
                        .or_else(|| m.pointer("/execution_capabilities/imageGeneration"))
                        .or_else(|| m.pointer("/execution_capabilities/image_generation"))
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| is_image_generation_model_id(mid));
                    if flagged {
                        return Ok(cfg.configured_route(conn, mid));
                    }
                }
            }
        }
    }

    Err(
        "No image generation model is configured. Add an image-capable model (such as `gpt-image-1`, `dall-e-3`, `imagen-3.0-generate-002`, or `gemini-2.5-flash-image`) to an OpenAI or Gemini connection, or set `llm.default_image_model` in your Nola config."
            .to_string(),
    )
}

fn is_connection_record_disabled(rec: &Value) -> bool {
    rec.get("enabled")
        .or_else(|| rec.pointer("/connection/enabled"))
        .and_then(Value::as_bool)
        == Some(false)
}

fn preferred_protocol_for_model(spec: &str) -> Option<&'static str> {
    let lower = spec.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    let base = base.strip_prefix("models/").unwrap_or(base);
    if base.starts_with("imagen") || base.starts_with("gemini") {
        Some("gemini")
    } else if base.starts_with("gpt-image") || base.starts_with("dall-e") {
        Some("openai")
    } else {
        None
    }
}

fn protocol_matches_affinity(protocol: ModelProtocol, affinity: &str) -> bool {
    match affinity {
        "gemini" => matches!(protocol, ModelProtocol::Gemini),
        "openai" => matches!(
            protocol,
            ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses
        ),
        _ => true,
    }
}

fn resolve_explicit_image_spec(
    store: &Store,
    cfg: &AppliedConfig,
    spec: &str,
) -> Result<ModelRouteConfig, String> {
    if let Some((cid, mid)) = resolve_requested_model_selection(store, cfg, spec) {
        if let Ok(route) = cfg.selected_route(Some(&cid), Some(&mid)) {
            if !protocol_supports_image_gen(route.protocol) {
                return Err(format!(
                    "Selected model '{spec}' uses protocol '{}' which does not support image generation.",
                    route.protocol.as_str()
                ));
            }
            return Ok(route);
        }
        if let Some(conn) = cfg.connection(&cid).filter(|c| protocol_supports_image_gen(c.model_protocol())) {
            return Ok(cfg.configured_route(conn, &mid));
        }
    }
    for (idx, _) in spec.rmatch_indices(':') {
        let cid = spec[..idx].trim();
        let mid = spec[idx + 1..].trim();
        if !cid.is_empty() && !mid.is_empty() {
            if let Some(conn) = cfg.connection(cid) {
                if !protocol_supports_image_gen(conn.model_protocol()) {
                    return Err(format!(
                        "Selected model '{spec}' uses protocol '{}' which does not support image generation.",
                        conn.model_protocol().as_str()
                    ));
                }
                return Ok(cfg.configured_route(conn, mid));
            }
        }
    }
    if let Some((conn, mid)) = cfg.model_selection(spec) {
        let route = cfg.configured_route(conn, mid);
        if !protocol_supports_image_gen(route.protocol) {
            return Err(format!(
                "Selected model '{spec}' uses protocol '{}' which does not support image generation.",
                route.protocol.as_str()
            ));
        }
        return Ok(route);
    }

    // Inspect discovered provider catalogs stored under `model_connection`, skipping disabled connections.
    let mut disabled_connections: HashSet<String> = HashSet::new();
    if let Ok(records) = store.list_module_records::<Value>("model_connection") {
        let spec_lower = spec.trim().to_ascii_lowercase();
        for rec in &records {
            let Some(cid) = rec
                .get("id")
                .or_else(|| rec.pointer("/connection/id"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if is_connection_record_disabled(rec) {
                disabled_connections.insert(cid.to_string());
                continue;
            }
            let Some(conn) = cfg.connection(cid) else {
                continue;
            };
            if !protocol_supports_image_gen(conn.model_protocol()) {
                continue;
            }
            if let Some(models) = rec.pointer("/catalog/models").and_then(Value::as_array) {
                for m in models {
                    let Some(mid) = m
                        .get("model_id")
                        .or_else(|| m.get("id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if mid.eq_ignore_ascii_case(&spec_lower) {
                        return Ok(cfg.configured_route(conn, mid));
                    }
                }
            }
        }
    }

    // Match bare model ID against enabled image-capable connections using protocol affinity.
    let affinity = preferred_protocol_for_model(spec);
    let enabled_conns = cfg.llm.connections.iter().filter(|c| {
        !disabled_connections.contains(&c.id) && protocol_supports_image_gen(c.model_protocol())
    });

    if let Some(aff) = affinity {
        if let Some(conn) = enabled_conns
            .clone()
            .find(|c| protocol_matches_affinity(c.model_protocol(), aff))
        {
            return Ok(cfg.configured_route(conn, spec));
        }
        return Err(format!(
            "Could not resolve image generation model '{spec}': no enabled {aff} connection is configured."
        ));
    }

    if let Some(conn) = enabled_conns.into_iter().next() {
        return Ok(cfg.configured_route(conn, spec));
    }
    Err(format!(
        "Could not resolve image generation model '{spec}'. Configure an OpenAI or Gemini connection first."
    ))
}

fn protocol_supports_image_gen(protocol: ModelProtocol) -> bool {
    matches!(
        protocol,
        ModelProtocol::OpenAiChat | ModelProtocol::OpenAiResponses | ModelProtocol::Gemini
    )
}

fn load_reference_images(
    ctx: &ToolContext,
    args: &Value,
) -> Result<Vec<ReferenceImage>, ToolExecutionResult> {
    let Some(paths) = args.get("reference_paths").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    if paths.len() > MAX_REFERENCE_IMAGES {
        return Err(ToolExecutionResult::err_structured(
            "invalid_argument",
            format!("Too many reference images (max {MAX_REFERENCE_IMAGES})."),
            None,
        ));
    }
    let canon_ws =
        fs::canonicalize(&ctx.workspace_root).unwrap_or_else(|_| ctx.workspace_root.clone());
    let mut out = Vec::with_capacity(paths.len());
    for item in paths {
        let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(ToolExecutionResult::err_structured(
                "invalid_argument",
                "Each entry in 'reference_paths' must be a non-empty file path string.",
                None,
            ));
        };
        let candidate = Path::new(raw);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            ctx.workspace_root.join(candidate)
        };
        if !path_within_workspace(&ctx.workspace_root, &resolved) {
            return Err(ToolExecutionResult::err_structured(
                "workspace_escape",
                format!("Reference image '{raw}' escapes the active workspace root."),
                None,
            ));
        }
        let canon_ref = fs::canonicalize(&resolved).map_err(|e| {
            ToolExecutionResult::err_structured(
                "reference_image_not_found",
                format!("Failed to inspect reference image '{}': {e}", resolved.display()),
                None,
            )
        })?;
        if !canon_ref.starts_with(&canon_ws) {
            return Err(ToolExecutionResult::err_structured(
                "workspace_escape",
                format!("Reference image '{raw}' escapes the active workspace root."),
                None,
            ));
        }
        let pre_meta = fs::symlink_metadata(&canon_ref).map_err(|e| {
            ToolExecutionResult::err_structured(
                "reference_image_not_found",
                format!("Failed to inspect reference image '{}': {e}", resolved.display()),
                None,
            )
        })?;
        if !pre_meta.file_type().is_file() {
            return Err(ToolExecutionResult::err_structured(
                "invalid_argument",
                format!("Reference image path is not a regular file: '{}'", resolved.display()),
                None,
            ));
        }
        let file = fs::File::open(&canon_ref).map_err(|e| {
            ToolExecutionResult::err_structured(
                "io_error",
                format!("Failed to open reference image '{}': {e}", resolved.display()),
                None,
            )
        })?;
        let meta = file.metadata().map_err(|e| {
            ToolExecutionResult::err_structured(
                "io_error",
                format!("Failed to stat reference image '{}': {e}", resolved.display()),
                None,
            )
        })?;
        if !meta.file_type().is_file() {
            return Err(ToolExecutionResult::err_structured(
                "invalid_argument",
                format!("Reference image path is not a regular file: '{}'", resolved.display()),
                None,
            ));
        }
        if meta.len() > MAX_REFERENCE_FILE_BYTES {
            return Err(ToolExecutionResult::err_structured(
                "invalid_argument",
                format!(
                    "Reference image '{}' exceeds {} byte limit.",
                    resolved.display(),
                    MAX_REFERENCE_FILE_BYTES
                ),
                None,
            ));
        }
        let mut bytes = Vec::new();
        file.take(MAX_REFERENCE_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| {
                ToolExecutionResult::err_structured(
                    "io_error",
                    format!("Failed to read reference image '{}': {e}", resolved.display()),
                    None,
                )
            })?;
        if bytes.len() as u64 > MAX_REFERENCE_FILE_BYTES {
            return Err(ToolExecutionResult::err_structured(
                "invalid_argument",
                format!("Reference image '{}' exceeds size limit.", resolved.display()),
                None,
            ));
        }
        let mime_type = sniff_image_mime(&canon_ref, &bytes).to_string();
        let filename = canon_ref
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("reference.png")
            .to_string();
        out.push(ReferenceImage {
            bytes,
            mime_type,
            filename,
        });
    }
    Ok(out)
}

fn resolve_output_path(
    ctx: &ToolContext,
    fallback_dir: &Path,
    output_path: Option<&str>,
    artifact_id: &str,
    ext: &str,
    idx: usize,
    total: usize,
) -> Result<PathBuf, ToolExecutionResult> {
    if let Some(rel) = output_path {
        let rel_path = Path::new(rel);
        let candidate = if rel_path.is_absolute() {
            rel_path.to_path_buf()
        } else {
            ctx.workspace_root.join(rel_path)
        };
        if !path_within_workspace(&ctx.workspace_root, &candidate) {
            return Err(ToolExecutionResult::err_structured(
                "workspace_escape",
                format!("output_path '{rel}' escapes the active workspace root."),
                None,
            ));
        }
        if candidate.is_dir() || rel.ends_with('/') || rel.ends_with('\\') {
            return Ok(candidate.join(format!("img-{artifact_id}.{ext}")));
        }
        let candidate = if candidate.extension().is_none() {
            let fname = candidate
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image");
            candidate.with_file_name(format!("{fname}.{ext}"))
        } else {
            candidate
        };
        if total <= 1 {
            return Ok(candidate);
        }
        let stem = candidate
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image");
        let file_ext = candidate
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or(ext);
        let numbered = format!("{stem}-{}.{file_ext}", idx + 1);
        return Ok(candidate.with_file_name(numbered));
    }

    let base_dir = if ctx.workspace_root.is_dir() {
        ctx.workspace_root
            .join(".nola")
            .join("artifacts")
            .join("images")
    } else {
        fallback_dir.to_path_buf()
    };
    Ok(base_dir.join(format!("img-{artifact_id}.{ext}")))
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

fn sniff_image_mime(path: &Path, bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif";
    }
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "image/png",
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn read_existing_sha256(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(sha256_hex(&bytes))
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("img"),
        new_id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}
