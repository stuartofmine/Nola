// SPDX-License-Identifier: AGPL-3.0-only
//! Desktop automation via the macOS Python helper or the native Windows worker:
//! - Persistent warm `--serve` NDJSON worker process (eliminates per-call Python cold-start!)
//! - Strongly-typed top-level schema (plus backwards-compatible `params`/`args` object merge)
//! - Cooperative cancellation (`ctx.cancel`) + subprocess timeout + process-group `SIGKILL`
//! - Auto-scales Retina screenshots to a clean logical `max_width` (default 1280px) with explicit
//!   `coordinate_space` metadata (`original_width`, `original_height`, `image_width`, `image_height`,
//!   `scale_x`, `scale_y`) for accurate VLM grounding
//! - Supports `zoom` (pinpoint regional capture) and `include_screenshot: true` (Act-then-Observe)

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use nola_types::{
    sha256_hex, CapabilityDomain, MediaAttachment, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde_json::{json, Map, Value};

use crate::process_util::configure_process_group;
use crate::{ToolContext, ToolHandler};

#[cfg(not(windows))]
const COMPUTER_HELPER_PY: &str = include_str!("computer_helper.py");
const COMPUTER_TIMEOUT_SECS: u64 = 30;
const MAX_COMPUTER_TIMEOUT_SECS: u64 = 120;
const DEFAULT_MAX_SCREENSHOT_WIDTH: u32 = 1280;
const MAX_STDERR_BYTES: usize = 4096;

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LogicalScreenRect {
    pub width: f64,
    pub height: f64,
    pub origin_x: f64,
    pub origin_y: f64,
}

fn rect_from_fields(obj: &Value, w_keys: &[&str], h_keys: &[&str], x_keys: &[&str], y_keys: &[&str]) -> Option<LogicalScreenRect> {
    let pick = |keys: &[&str]| keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_f64));
    let (width, height) = (pick(w_keys)?, pick(h_keys)?);
    (width > 0.0 && height > 0.0).then(|| LogicalScreenRect {
        width,
        height,
        origin_x: pick(x_keys).unwrap_or(0.0),
        origin_y: pick(y_keys).unwrap_or(0.0),
    })
}

/// Extract logical screen dimensions from helper JSON output (direct fields or `Screen details:` line).
pub(crate) fn extract_logical_screen_rect(parsed: &Value) -> Option<LogicalScreenRect> {
    if let Some(r) = rect_from_fields(parsed, &["logical_width"], &["logical_height"], &["origin_x"], &["origin_y"]) {
        return Some(r);
    }
    if let Some(region) = parsed.get("region") {
        if let Some(r) = rect_from_fields(region, &["width"], &["height"], &["x"], &["y"]) {
            return Some(r);
        }
    }
    parsed.get("text").and_then(Value::as_str)?.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("Screen details:")?;
        let details: Value = serde_json::from_str(rest.trim()).ok()?;
        rect_from_fields(
            &details,
            &["width", "coordinate_width"],
            &["height", "coordinate_height"],
            &["origin_x", "coordinate_x"],
            &["origin_y", "coordinate_y"],
        )
    })
}

/// Compute `coordinate_space` metadata mapping image pixels to logical screen points.
/// Uses true logical screen dimensions when available so Retina 2x captures do not double-scale.
pub(crate) fn compute_coordinate_space(
    orig_w: u32,
    orig_h: u32,
    img_w: u32,
    img_h: u32,
    resized: bool,
    logical: Option<LogicalScreenRect>,
) -> Value {
    let (logical_w, logical_h, origin_x, origin_y) = match logical {
        Some(r) if r.width > 0.0 && r.height > 0.0 => (r.width, r.height, r.origin_x, r.origin_y),
        _ => (orig_w as f64, orig_h as f64, 0.0, 0.0),
    };
    let scale_x = logical_w / (img_w.max(1) as f64);
    let scale_y = logical_h / (img_h.max(1) as f64);
    json!({
        "original_width": orig_w,
        "original_height": orig_h,
        "logical_width": logical_w,
        "logical_height": logical_h,
        "origin_x": origin_x,
        "origin_y": origin_y,
        "image_width": img_w,
        "image_height": img_h,
        "scale_x": scale_x,
        "scale_y": scale_y,
        "resized": resized
    })
}

/// Returns true only for read-only computer actions that are safe to retry after an unexpected worker crash.
pub(crate) fn is_read_only_computer_action(action: &str) -> bool {
    let normalized = action
        .trim()
        .strip_prefix("computer_")
        .unwrap_or(action.trim())
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "status"
            | "screenshot"
            | "screenshot_window"
            | "screenshot_element"
            | "zoom"
            | "observe"
            | "accessibility_snapshot"
            | "list_displays"
            | "list_windows"
            | "list_apps"
            | "get_position"
            | "read_text"
            | "find_text"
            | "element_at"
            | "get_clipboard"
    )
}

/// Compute the effective timeout honoring `timeout_ms` / `duration_ms` up to 120s.
pub(crate) fn effective_timeout(params: &Value) -> Duration {
    let req_ms = params
        .get("timeout_ms")
        .and_then(|v| v.as_u64())
        .into_iter()
        .chain(params.get("duration_ms").and_then(|v| v.as_u64()))
        .chain(
            params
                .get("timeout_sec")
                .and_then(|v| v.as_u64())
                .map(|s| s.saturating_mul(1000)),
        )
        .max()
        .unwrap_or(0);
    let with_grace_secs = if req_ms > 0 {
        (req_ms.saturating_add(5_000)).div_ceil(1000)
    } else {
        COMPUTER_TIMEOUT_SECS
    };
    let clamped = with_grace_secs.clamp(COMPUTER_TIMEOUT_SECS, MAX_COMPUTER_TIMEOUT_SECS);
    Duration::from_secs(clamped)
}

#[cfg(windows)]
fn materialize_private_helper() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn materialize_private_helper() -> Result<PathBuf, String> {
    let base = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(".nola/runtime");
    materialize_private_helper_in(&base)
}

#[cfg(not(windows))]
fn materialize_private_helper_in(base: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(base).map_err(|e| format!("failed to create helper dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(base, fs::Permissions::from_mode(0o700));
    }
    let hash = &sha256_hex(COMPUTER_HELPER_PY.as_bytes())[..12];
    let path = base.join(format!("computer_helper_{hash}.py"));
    if !path.is_file() {
        let tmp_name = format!(
            ".computer_helper_{hash}.{}.{}.tmp",
            std::process::id(),
            NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed)
        );
        let tmp_path = base.join(tmp_name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .map_err(|e| format!("failed to create temp computer helper: {e}"))?;
        if let Err(e) = file
            .write_all(COMPUTER_HELPER_PY.as_bytes())
            .and_then(|_| file.flush())
        {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("failed to write computer helper: {e}"));
        }
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
        }
        if let Err(e) = fs::rename(&tmp_path, &path) {
            let _ = fs::remove_file(&tmp_path);
            if !path.is_file() {
                return Err(format!("failed to install computer helper: {e}"));
            }
        }
    }
    Ok(path)
}

/// Read `(width, height)` directly from a PNG file's 24-byte IHDR header.
pub(crate) fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        None
    } else {
        Some((w, h))
    }
}

/// Downscale oversized Retina PNG screenshots on macOS using built-in `sips` so VLM coordinates
/// stay crisp and token-efficient. Returns `(bytes, coordinate_space_json)`.
fn load_and_scale_screenshot(
    path: &Path,
    max_width: u32,
    logical: Option<LogicalScreenRect>,
) -> Option<(Vec<u8>, Value)> {
    const MAX_SCREENSHOT_BYTES: u64 = 20 * 1024 * 1024;
    let (_, orig_bytes) = crate::file_pipeline::read_regular_file_bounded(path, MAX_SCREENSHOT_BYTES).ok()?;
    let (orig_w, orig_h) = png_dimensions(&orig_bytes)?;
    #[allow(unused_variables)]
    let clamped_max = max_width.clamp(320, 4096);

    #[cfg(windows)]
    if orig_w > clamped_max || orig_bytes.len() > 20 * 1024 * 1024 {
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&orig_bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16_384);
        limits.max_image_height = Some(16_384);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().ok()?;
        let scaled = image.resize(clamped_max.min(orig_w), 4096, image::imageops::FilterType::Triangle);
        let mut data = std::io::Cursor::new(Vec::new());
        scaled.write_to(&mut data, image::ImageFormat::Png).ok()?;
        return Some((
            data.into_inner(),
            compute_coordinate_space(orig_w, orig_h, scaled.width(), scaled.height(), true, logical),
        ));
    }
    #[cfg(target_os = "macos")]
    if orig_w > clamped_max {
        let scaled_path = path.with_extension("scaled.png");
        let ok = Command::new("sips")
            .args([
                "-Z",
                &clamped_max.to_string(),
                "--out",
                &scaled_path.display().to_string(),
                &path.display().to_string(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            if let Ok(scaled_bytes) = fs::read(&scaled_path) {
                let _ = fs::remove_file(&scaled_path);
                if let Some((img_w, img_h)) = png_dimensions(&scaled_bytes) {
                    return Some((
                        scaled_bytes,
                        compute_coordinate_space(orig_w, orig_h, img_w, img_h, true, logical),
                    ));
                }
            }
            let _ = fs::remove_file(&scaled_path);
        }
    }

    Some((
        orig_bytes,
        compute_coordinate_space(orig_w, orig_h, orig_w, orig_h, false, logical),
    ))
}

struct ComputerWorker {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<Result<String, String>>,
    stderr_buf: Arc<Mutex<String>>,
    helper_path: PathBuf,
}

impl ComputerWorker {
    fn spawn(helper_path: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut cmd = Command::new(helper_path);
            cmd.arg("--internal-computer-worker").creation_flags(0x08000000);
            cmd
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut cmd = Command::new("python3");
            cmd.arg(helper_path).arg("--serve");
            cmd
        };
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_process_group(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("computer worker failed to start: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "computer worker missing stdin".to_string())?;
        let stdout: ChildStdout = child
            .stdout
            .take()
            .ok_or_else(|| "computer worker missing stdout".to_string())?;
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let buf_clone = Arc::clone(&stderr_buf);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 1024];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let piece = String::from_utf8_lossy(&chunk[..n]);
                            let mut guard = buf_clone.lock().unwrap_or_else(|e| e.into_inner());
                            guard.push_str(&piece);
                            if guard.len() > MAX_STDERR_BYTES {
                                let drain_to = guard.len() - MAX_STDERR_BYTES;
                                let mut boundary = drain_to;
                                while !guard.is_char_boundary(boundary) && boundary < guard.len() {
                                    boundary += 1;
                                }
                                guard.drain(..boundary);
                            }
                        }
                    }
                }
            });
        }
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = tx.send(Err("computer worker stdout closed".into()));
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("computer worker read error: {e}")));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            rx,
            stderr_buf,
            helper_path: helper_path.to_path_buf(),
        })
    }

    fn stderr_tail(&self) -> String {
        self.stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trim()
            .to_string()
    }

    fn annotate_err(&self, base: String) -> String {
        let tail = self.stderr_tail();
        if tail.is_empty() {
            base
        } else {
            format!("{base} (stderr: {tail})")
        }
    }

    fn kill_group(&mut self) {
        crate::process_util::kill_process_group(&mut self.child, Duration::from_millis(150));
    }

    fn call(
        &mut self,
        request: &Value,
        timeout: Duration,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let mut framed = request.clone();
        if let Some(obj) = framed.as_object_mut() {
            obj.insert("req_id".into(), json!(req_id));
        }
        let mut line = framed.to_string();
        line.push('\n');
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("computer operation cancelled".into());
        }
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| self.annotate_err(format!("computer worker write failed: {e}")))?;

        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("computer action cancelled".into());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("computer action timed out after {}s", timeout.as_secs()));
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            match self.rx.recv_timeout(wait) {
                Ok(Ok(reply)) => {
                    let trimmed = reply.trim().to_string();
                    if let Ok(val) = serde_json::from_str::<Value>(&trimmed) {
                        if let Some(resp_id) = val.get("req_id").and_then(|v| v.as_u64()) {
                            if resp_id != req_id {
                                return Err(self.annotate_err(format!(
                                    "computer worker framing desync: expected req_id {req_id}, got {resp_id}"
                                )));
                            }
                        }
                    }
                    return Ok(trimmed);
                }
                Ok(Err(e)) => return Err(self.annotate_err(e)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(self.annotate_err("computer worker disconnected".into()));
                }
            }
        }
    }
}

impl Drop for ComputerWorker {
    fn drop(&mut self) {
        self.kill_group();
    }
}

fn worker_pool() -> &'static Mutex<Option<ComputerWorker>> {
    static POOL: OnceLock<Mutex<Option<ComputerWorker>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(None))
}

/// Encode a screenshot PNG referenced by `output["path"]` into a resized `MediaAttachment`
/// and attach `coordinate_space` metadata (shared by native macOS `MacComputerUseService` bridge).
pub fn attach_screenshot_media_from_output(
    output: &mut Value,
    max_width: u32,
    remove_temp_file: bool,
) -> Vec<MediaAttachment> {
    let mut media = Vec::new();
    let Some(shot_path) = output.get("screenshot_path").or_else(|| output.get("path")).and_then(Value::as_str).map(ToString::to_string) else {
        return media;
    };
    if !shot_path.ends_with(".png") {
        return media;
    }
    let logical_rect = extract_logical_screen_rect(output);
    let capped_width = if max_width == 0 {
        DEFAULT_MAX_SCREENSHOT_WIDTH
    } else {
        max_width.clamp(320, 4096)
    };
    if let Some((bytes, coord_space)) =
        load_and_scale_screenshot(Path::new(&shot_path), capped_width, logical_rect)
    {
        if bytes.len() <= 20 * 1024 * 1024 {
            if let Some(obj) = output.as_object_mut() {
                obj.insert("coordinate_space".into(), coord_space);
            }
            media.push(MediaAttachment {
                mime_type: "image/png".into(),
                filename: "desktop_screenshot.png".into(),
                sha256: sha256_hex(&bytes),
                raw_bytes_len: bytes.len(),
                document: None,
                bytes_base64: B64.encode(&bytes),
            });
        }
    }
    let path = Path::new(&shot_path);
    if remove_temp_file && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("nola-screenshot-"))
        && path.parent().and_then(|p| p.canonicalize().ok()).is_some_and(|dir| std::env::temp_dir().canonicalize().is_ok_and(|tmp| tmp == dir)) {
        let _ = fs::remove_file(Path::new(&shot_path));
    }
    media
}

fn call_persistent_worker(
    helper_path: &Path,
    request: &Value,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    allow_retry: bool,
) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let remaining = || -> Result<Duration, String> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("computer operation cancelled".into());
        }
        deadline.checked_duration_since(Instant::now()).ok_or_else(|| "computer operation timed out".into())
    };
    let mut guard = loop {
        let budget = remaining()?;
        match worker_pool().try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(err)) => break err.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(budget.min(Duration::from_millis(15))),
        }
    };
    // Ensure a live worker exists for this helper_path
    let needs_spawn = match guard.as_mut() {
        Some(w) => w.helper_path != helper_path || matches!(w.child.try_wait(), Ok(Some(_))),
        None => true,
    };
    if needs_spawn {
        *guard = Some(ComputerWorker::spawn(helper_path)?);
    }
    let first = guard.as_mut().unwrap().call(request, remaining()?, cancel);
    match first {
        Ok(out) => Ok(out),
        Err(err) if err.contains("cancelled") || err.contains("timed out") => {
            // Kill wedged/cancelled worker immediately so next turn gets a clean worker
            *guard = None;
            Err(err)
        }
        Err(err) => {
            // Worker died or desynced -> drop broken worker immediately.
            // Never blindly retry mutating actions; only retry read-only actions once.
            *guard = None;
            if !allow_retry {
                return Err(err);
            }
            remaining()?;
            let mut fresh = ComputerWorker::spawn(helper_path)?;
            let second = fresh.call(request, remaining()?, cancel);
            if second.is_ok() {
                *guard = Some(fresh);
            }
            second
        }
    }
}

/// Merge top-level typed tool arguments with optional legacy `params` / `args` object.
pub(crate) fn merge_computer_params(args: &Value) -> Value {
    let mut merged = Map::new();
    if let Some(nested) = args
        .get("params")
        .or_else(|| args.get("args"))
        .and_then(|v| v.as_object())
    {
        for (k, v) in nested {
            merged.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            if matches!(k.as_str(), "action" | "params" | "args") {
                continue;
            }
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Value::Object(merged)
}

pub struct ComputerTool;

mod guidance;
#[cfg(target_os = "macos")]
mod codex;
#[cfg(target_os = "macos")]
pub use codex::{try_codex, DesktopApproval};
#[cfg(target_os = "macos")]
pub(crate) use codex::CodexSession;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::serve as serve_windows_worker;

// Preserve the structured error code for integrations without showing it in localized UI copy.
fn guided_error(message: &str, extra: Option<Value>) -> ToolExecutionResult {
    let mut result = ToolExecutionResult::err_structured("computer_error", message, extra);
    if let nola_types::ToolModelPayload::Structured { ui_summary, .. } = &mut result.payload {
        *ui_summary = message.to_owned();
    }
    result
}

impl ToolHandler for ComputerTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "computer".into(),
                #[cfg(windows)]
                description: "Control native Windows desktop apps via Win32 and UI Automation (ONLY for native desktop apps — NEVER use computer for web pages or Chrome/browsers; use the browser tool instead and guide the user to connect the Nola Native Browser Bridge Chrome extension or managed debugging browser if unavailable). Start with status and observe. Coordinates are physical pixels. Use coordinate_space origin and scale to map screenshot pixels. Use element_id from a fresh snapshot. Specify a unique window title or process name for window actions. open_item accepts HTTP(S) URLs only. quit_app requests closure of one uniquely matched window. Use maximize/restore for window size. If post_action_screenshot is false, observe again without repeating input.".into(),
                #[cfg(not(windows))]
                description: "Control native desktop apps via OS automation (ONLY for native desktop apps such as Finder, TextEdit, or System Settings — NEVER use computer for web pages or Chrome/browsers; use the browser tool instead and guide the user to connect the Nola Native Browser Bridge Chrome extension or managed debugging browser if unavailable). For native apps on macOS, use list_apps then pass app (a running bundle ID) with observe, accessibility_snapshot, screenshot_window, read_text, type_text, press_key or hotkey. Prefer click_element or set_element_value with the complete element_id from the latest snapshot. Codex Computer Use is preferred where supported. Its app images are window-relative, never screen coordinates. Never retry a denied or uncertain action on a different backend. Persistent warm worker with auto-scaled logical screenshots (coordinate_space metadata), regional zoom, accessibility tree, OCR text search, and optional post-action screenshot. Prefer accessibility/text targeting (click_element, click_text, type_element, select_menu) over raw coordinates when available; use zoom on dense areas before clicking tiny icons.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "status",
                                "observe",
                                "screenshot",
                                "screenshot_window",
                                "screenshot_element",
                                "zoom",
                                "list_displays",
                                "list_windows",
                                "list_apps",
                                "list_menus",
                                "accessibility_snapshot",
                                "read_text",
                                "find_text",
                                "element_at",
                                "get_position",
                                "click",
                                "click_element",
                                "click_text",
                                "move_mouse",
                                "drag",
                                "drag_element",
                                "type_text",
                                "type_element",
                                "set_element_value",
                                "press_key",
                                "hotkey",
                                "scroll",
                                "scroll_element",
                                "activate_app",
                                "focus_window",
                                "close_window",
                                "perform_window_action",
                                "select_menu",
                                "get_clipboard",
                                "set_clipboard",
                                "copy_selection",
                                "wait",
                                "wait_for_element",
                                "wait_for_text",
                                "wait_for_window",
                                "wait_for_app",
                                "open_item",
                                "quit_app"
                            ],
                            "description": "Desktop automation action"
                        },
                        "x": { "type": "number", "description": "Logical screen X coordinate (for click/move_mouse/scroll/element_at/drag start)" },
                        "y": { "type": "number", "description": "Logical screen Y coordinate (for click/move_mouse/scroll/element_at/drag start)" },
                        "start_x": { "type": "number", "description": "Start X coordinate for drag (alias for x)" },
                        "start_y": { "type": "number", "description": "Start Y coordinate for drag (alias for y)" },
                        "end_x": { "type": "number", "description": "Target X coordinate for drag" },
                        "end_y": { "type": "number", "description": "Target Y coordinate for drag" },
                        "display_id": { "type": "integer", "description": "Display ID from list_displays for a full display capture. Omit display_index." },
                        "display_index": { "type": "integer", "minimum": 1, "description": "One-based display number from list_displays. Omit display_id." },
                        "width": { "type": "number", "description": "Crop width for screenshot, with x, y and height" },
                        "height": { "type": "number", "description": "Crop height for screenshot, with x, y and width" },
                        "region": {
                            "type": "object",
                            "description": "Logical screen rectangle {x, y, width, height} for action=zoom",
                            "properties": {
                                "x": { "type": "number" },
                                "y": { "type": "number" },
                                "width": { "type": "number" },
                                "height": { "type": "number" }
                            }
                        },
                        "text": { "type": "string", "description": "Text to type, search, or click" },
                        "value": { "type": "string", "description": "Value to set on an accessibility element (set_element_value)" },
                        "key": { "type": "string", "description": "Single key name for press_key (e.g. 'Enter', 'Tab', 'Escape')" },
                        "keys": { "type": "array", "items": { "type": "string" }, "description": "Key chord for hotkey (e.g. ['Command', 'c'])" },
                        "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "Mouse button (default 'left')" },
                        "clicks": { "type": "integer", "description": "Click count (1=single, 2=double)" },
                        "delta_x": { "type": "integer", "description": "Horizontal scroll delta" },
                        "delta_y": { "type": "integer", "description": "Vertical scroll delta" },
                        "app": { "type": "string", "description": "Target native desktop application name (e.g. 'Finder', 'TextEdit', 'System Settings' — do not use for web browsers; use the browser tool instead)" },
                        "window": { "type": "string", "description": "Target window title or substring" },
                        "window_action": { "type": "string", "description": "Sub-action for perform_window_action (raise, minimize, zoom, enter_full_screen, exit_full_screen, toggle_full_screen)" },
                        "query": { "type": "string", "description": "Accessibility/OCR search query" },
                        "source": { "type": "string", "enum": ["any", "accessibility", "ocr"], "description": "Text search source" },
                        "element_id": { "type": "string", "description": "Element ID from accessibility_snapshot/observe" },
                        "element_action": { "type": "string", "description": "AX sub-action for perform_element_action (e.g. 'AXPress', 'AXShowMenu')" },
                        "role": { "type": "string", "description": "Optional AX role filter (e.g. 'AXButton', 'AXTextField')" },
                        "menu_path": { "type": "array", "items": { "type": "string" }, "description": "Menu item path for select_menu (e.g. ['File', 'New Window'])" },
                        "target": { "type": "string", "description": "File path or URL target for open_item" },
                        "duration_ms": { "type": "integer", "description": "Duration in ms for wait or drag (up to 120000ms)" },
                        "timeout_ms": { "type": "integer", "description": "Timeout in ms for wait_for_* actions (up to 120000ms)" },
                        "include_screenshot": { "type": "boolean", "description": "Set false to skip optional screenshots. A screenshot_warning after a successful action means observe again, never repeat the action." },
                        "settle_ms": { "type": "integer", "minimum": 0, "maximum": 3000, "description": "Post-action settle delay in ms when include_screenshot=true (default 250)" },
                        "max_width": { "type": "integer", "description": "Max screenshot width in pixels (default 1280 for token-efficient VLM grounding)" },
                        "params": {
                            "type": "object",
                            "description": "Optional legacy nested action parameters object (merged with top-level fields)"
                        }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(action) = args
            .get("action")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return ToolExecutionResult::err_structured(
                "missing_param",
                "missing required 'action'",
                None,
            );
        };
        let guide = guidance::Guide::for_locale(ctx.locale);
        let status = matches!(action, "status" | "computer_status");
        if !cfg!(any(target_os = "macos", windows)) && !matches!(action, "wait" | "computer_wait") {
            if status {
                return ToolExecutionResult::ok_structured(
                    json!({"ok": true, "text": guide.unsupported, "details": {
                        "platform": std::env::consts::OS, "desktop_control_supported": false
                    }}),
                    guide.unsupported,
                );
            }
            return guided_error(guide.unsupported, None);
        }
        #[cfg(target_os = "macos")]
        if let Some(result) = try_codex(ctx, &args, || {
            ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
        }) {
            return result;
        }
        let helper = match materialize_private_helper() {
            Ok(p) => p,
            Err(e) => return ToolExecutionResult::err_structured("helper_error", e, None),
        };
        let helper_action = if action.starts_with("computer_") {
            action.to_string()
        } else {
            format!("computer_{action}")
        };
        let params = merge_computer_params(&args);
        let max_width = params
            .get("max_width")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(DEFAULT_MAX_SCREENSHOT_WIDTH);
        let timeout = effective_timeout(&params);
        let allow_retry = is_read_only_computer_action(action);
        let user_supplied_path = params
            .get("path")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
        let capture_dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(e) => return ToolExecutionResult::err_structured("computer_worker_error", e.to_string(), None),
        };
        let request = json!({
            "state_dir": capture_dir.path(),
            "action": helper_action,
            "args": params
        });

        let stdout = match call_persistent_worker(
            &helper,
            &request,
            timeout,
            ctx.cancel.as_deref(),
            allow_retry && !user_supplied_path,
        ) {
            Ok(s) => s,
            Err(e) if e.contains("timed out") => {
                return ToolExecutionResult::err_structured("computer_timeout", e, None);
            }
            Err(e) if e.contains("cancelled") => {
                return ToolExecutionResult::err_structured("computer_cancelled", e, None);
            }
            Err(e) => {
                return ToolExecutionResult::err_structured("computer_worker_error", e, None);
            }
        };

        let mut parsed: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|_| json!({"ok": false, "text": stdout}));

        // Never interpret OCR, clipboard or window text as a local filename.
        let shot_path = parsed.get("screenshot_path").and_then(Value::as_str)
            .filter(|p| user_supplied_path || Path::new(p).starts_with(capture_dir.path()))
            .map(str::to_owned);

        let logical_rect = extract_logical_screen_rect(&parsed);

        let mut media = Vec::new();
        if let Some(sp) = shot_path.as_deref() {
            if sp.ends_with(".png") {
                if let Some((bytes, coord_space)) =
                    load_and_scale_screenshot(Path::new(sp), max_width, logical_rect)
                {
                    if bytes.len() <= 20 * 1024 * 1024 {
                        if let Some(obj) = parsed.as_object_mut() {
                            obj.insert("coordinate_space".into(), coord_space);
                        }
                        media.push(MediaAttachment {
                            mime_type: "image/png".into(),
                            filename: "desktop_screenshot.png".into(),
                            sha256: sha256_hex(&bytes),
                            raw_bytes_len: bytes.len(),
                            document: None,
                            bytes_base64: B64.encode(&bytes),
                        });
                    }
                }
            }
        }

        #[cfg(windows)]
        if shot_path.is_some() && media.is_empty() {
            if parsed["post_action_screenshot"] == true {
                parsed["post_action_screenshot"] = json!(false);
            } else {
                return guided_error(win::message(ctx.locale, "capture"), None);
            }
        }
        #[cfg(windows)]
        if let Some(code) = parsed["windows_error"].as_str() {
            let message = win::message(ctx.locale, code);
            parsed["text"] = json!(message);
            parsed["display"] = json!(message);
            return guided_error(message, Some(parsed));
        }
        #[cfg(windows)]
        let warning = if status && parsed["interactive"] == false {
            let msg = win::message(ctx.locale, "desktop");
            parsed["permission_guidance"] = json!(msg);
            Some(msg.to_owned())
        } else if parsed["post_action_screenshot"] == false {
            let msg = win::message(ctx.locale, "post_capture");
            parsed["screenshot_warning"] = json!(msg);
            Some(msg.to_owned())
        } else {
            None
        };
        let guidance = guide.apply(&mut parsed, status);
        #[cfg(windows)]
        let guidance = guidance.or(warning);
        let is_err = parsed
            .get("ok")
            .and_then(|v| v.as_bool())
            .map(|ok| !ok)
            .unwrap_or(false);
        if is_err {
            if let Some(hint) = guidance {
                return guided_error(&hint, Some(parsed));
            }
            let msg = parsed
                .get("error")
                .or_else(|| parsed.get("message"))
                .or_else(|| parsed.get("text"))
                .or_else(|| parsed.get("display"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("computer action failed")
                .to_string();
            ToolExecutionResult::err_structured("computer_error", msg, Some(parsed))
        } else {
            ToolExecutionResult::ok_structured(
                parsed,
                guidance
                    .map(|hint| format!("⚠ {hint}"))
                    .unwrap_or_else(|| format!("Computer action '{action}' completed")),
            )
            .with_media(media)
        }
    }
}
