// SPDX-License-Identifier: Apache-2.0
//! Native Computer Use desktop automation tool (`computer`) wrapping `computer_helper.py`:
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

use crate::{ToolContext, ToolHandler};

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

/// Extract logical screen dimensions from helper JSON output (direct fields or `Screen details:` line).
pub(crate) fn extract_logical_screen_rect(parsed: &Value) -> Option<LogicalScreenRect> {
    if let (Some(w), Some(h)) = (
        parsed.get("logical_width").and_then(|v| v.as_f64()),
        parsed.get("logical_height").and_then(|v| v.as_f64()),
    ) {
        if w > 0.0 && h > 0.0 {
            return Some(LogicalScreenRect {
                width: w,
                height: h,
                origin_x: parsed.get("origin_x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                origin_y: parsed.get("origin_y").and_then(|v| v.as_f64()).unwrap_or(0.0),
            });
        }
    }
    if let Some(region) = parsed.get("region").and_then(|v| v.as_object()) {
        if let (Some(w), Some(h)) = (
            region.get("width").and_then(|v| v.as_f64()),
            region.get("height").and_then(|v| v.as_f64()),
        ) {
            if w > 0.0 && h > 0.0 {
                return Some(LogicalScreenRect {
                    width: w,
                    height: h,
                    origin_x: region.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    origin_y: region.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
                });
            }
        }
    }
    if let Some(text) = parsed.get("text").and_then(|v| v.as_str()) {
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("Screen details:") {
                if let Ok(details) = serde_json::from_str::<Value>(rest.trim()) {
                    let w = details
                        .get("width")
                        .or_else(|| details.get("coordinate_width"))
                        .and_then(|v| v.as_f64());
                    let h = details
                        .get("height")
                        .or_else(|| details.get("coordinate_height"))
                        .and_then(|v| v.as_f64());
                    if let (Some(w), Some(h)) = (w, h) {
                        if w > 0.0 && h > 0.0 {
                            let ox = details
                                .get("origin_x")
                                .or_else(|| details.get("coordinate_x"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            let oy = details
                                .get("origin_y")
                                .or_else(|| details.get("coordinate_y"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            return Some(LogicalScreenRect {
                                width: w,
                                height: h,
                                origin_x: ox,
                                origin_y: oy,
                            });
                        }
                    }
                }
            }
        }
    }
    None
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

fn materialize_private_helper() -> Result<PathBuf, String> {
    let base = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(".nola/runtime");
    materialize_private_helper_in(&base)
}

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
    let orig_bytes = fs::read(path).ok()?;
    let (orig_w, orig_h) = png_dimensions(&orig_bytes)?;
    #[allow(unused_variables)]
    let clamped_max = max_width.clamp(320, 4096);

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
        let mut cmd = Command::new("python3");
        cmd.arg(helper_path)
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("python3 computer worker failed to start: {e}"))?;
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
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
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

/// Cleanly terminate and reap the persistent computer helper worker process, if running.
pub fn shutdown_computer_worker() {
    let mut guard = worker_pool().lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

fn call_persistent_worker(
    helper_path: &Path,
    request: &Value,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    allow_retry: bool,
) -> Result<String, String> {
    let mut guard = worker_pool().lock().unwrap_or_else(|e| e.into_inner());
    // Ensure a live worker exists for this helper_path
    let needs_spawn = match guard.as_mut() {
        Some(w) => w.helper_path != helper_path || matches!(w.child.try_wait(), Ok(Some(_))),
        None => true,
    };
    if needs_spawn {
        *guard = Some(ComputerWorker::spawn(helper_path)?);
    }
    let first = guard.as_mut().unwrap().call(request, timeout, cancel);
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
            let mut fresh = ComputerWorker::spawn(helper_path)?;
            let second = fresh.call(request, timeout, cancel);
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

impl ToolHandler for ComputerTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "computer".into(),
                description: "Control the local desktop GUI via native OS automation (persistent warm worker, auto-scaled logical screenshots with coordinate_space metadata, regional zoom, accessibility tree, OCR text search, and optional post-action screenshot). Prefer accessibility/text targeting (click_element, click_text, type_element, select_menu) over raw coordinates when available; use zoom on dense areas before clicking tiny icons.".into(),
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
                        "app": { "type": "string", "description": "Target application name (e.g. 'Safari', 'Finder')" },
                        "window": { "type": "string", "description": "Target window title or substring" },
                        "window_action": { "type": "string", "description": "Sub-action for perform_window_action (raise, minimize, zoom, enter_full_screen, exit_full_screen, toggle_full_screen)" },
                        "query": { "type": "string", "description": "Accessibility/OCR search query" },
                        "element_id": { "type": "string", "description": "Element ID from accessibility_snapshot/observe" },
                        "element_action": { "type": "string", "description": "AX sub-action for perform_element_action (e.g. 'AXPress', 'AXShowMenu')" },
                        "role": { "type": "string", "description": "Optional AX role filter (e.g. 'AXButton', 'AXTextField')" },
                        "menu_path": { "type": "array", "items": { "type": "string" }, "description": "Menu item path for select_menu (e.g. ['File', 'New Window'])" },
                        "target": { "type": "string", "description": "File path or URL target for open_item" },
                        "duration_ms": { "type": "integer", "description": "Duration in ms for wait or drag (up to 120000ms)" },
                        "timeout_ms": { "type": "integer", "description": "Timeout in ms for wait_for_* actions (up to 120000ms)" },
                        "include_screenshot": { "type": "boolean", "description": "Act-then-Observe: wait settle_ms after a mutating action and return a fresh screenshot in the same turn" },
                        "settle_ms": { "type": "integer", "description": "Post-action settle delay in ms when include_screenshot=true (default 250)" },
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
        let request = json!({
            "action": helper_action,
            "args": params
        });

        let stdout = match call_persistent_worker(
            &helper,
            &request,
            timeout,
            ctx.cancel.as_deref(),
            allow_retry,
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

        // Extract screenshot path from structured field OR `Screenshot: <path>` line in `text`
        let shot_path = parsed
            .get("screenshot_path")
            .or_else(|| parsed.get("path"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .or_else(|| {
                parsed.get("text").and_then(|v| v.as_str()).and_then(|t| {
                    t.lines().find_map(|l| {
                        l.trim()
                            .strip_prefix("Screenshot:")
                            .map(|p| p.trim().to_string())
                    })
                })
            });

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
                            bytes_base64: B64.encode(&bytes),
                        });
                    }
                }
                if !user_supplied_path {
                    let _ = fs::remove_file(Path::new(sp));
                }
            }
        }

        let is_err = parsed
            .get("ok")
            .and_then(|v| v.as_bool())
            .map(|ok| !ok)
            .unwrap_or(false);
        if is_err {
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
                format!("Computer action '{action}' completed"),
            )
            .with_media(media)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_computer_params_supports_both_top_level_and_legacy_params() {
        let merged = merge_computer_params(&json!({
            "action": "click",
            "x": 120,
            "y": 240,
            "include_screenshot": true,
            "params": { "button": "right", "x": 999 }
        }));
        // Legacy `params` takes precedence if duplicated, while top-level fields fill in cleanly
        assert_eq!(merged["button"], "right");
        assert_eq!(merged["x"], 999);
        assert_eq!(merged["y"], 240);
        assert_eq!(merged["include_screenshot"], true);
        assert!(merged.get("action").is_none());
    }

    #[test]
    fn png_dimensions_parses_ihdr_safely() {
        let mut fake_png = Vec::new();
        fake_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        fake_png.extend_from_slice(&13u32.to_be_bytes());
        fake_png.extend_from_slice(b"IHDR");
        fake_png.extend_from_slice(&2560u32.to_be_bytes());
        fake_png.extend_from_slice(&1600u32.to_be_bytes());
        assert_eq!(png_dimensions(&fake_png), Some((2560, 1600)));
        assert_eq!(png_dimensions(b"not a png"), None);
    }

    #[test]
    fn retina_2x_coordinate_space_uses_logical_dimensions_not_physical() {
        // 2880x1800 Retina 2x PNG on a 1440x900 logical display, downscaled to 1280x800:
        // true scale_x = 1440 / 1280 = 1.125 (NOT 2880 / 1280 = 2.25!)
        let logical = LogicalScreenRect {
            width: 1440.0,
            height: 900.0,
            origin_x: 0.0,
            origin_y: 0.0,
        };
        let cs = compute_coordinate_space(2880, 1800, 1280, 800, true, Some(logical));
        assert_eq!(cs["original_width"], 2880);
        assert_eq!(cs["original_height"], 1800);
        assert_eq!(cs["logical_width"], 1440.0);
        assert_eq!(cs["logical_height"], 900.0);
        assert_eq!(cs["origin_x"], 0.0);
        assert_eq!(cs["origin_y"], 0.0);
        assert_eq!(cs["image_width"], 1280);
        assert_eq!(cs["image_height"], 800);
        assert!((cs["scale_x"].as_f64().unwrap() - 1.125).abs() < 1e-9);
        assert!((cs["scale_y"].as_f64().unwrap() - 1.125).abs() < 1e-9);
        assert_eq!(cs["resized"], true);

        // Fallback when logical dimensions are unavailable uses orig_w / img_w
        let fallback = compute_coordinate_space(2560, 1600, 1280, 800, true, None);
        assert!((fallback["scale_x"].as_f64().unwrap() - 2.0).abs() < 1e-9);
        assert!((fallback["scale_y"].as_f64().unwrap() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn extract_logical_screen_rect_reads_top_level_and_text_details() {
        let direct = json!({
            "logical_width": 1512.0,
            "logical_height": 982.0,
            "origin_x": 0.0,
            "origin_y": 0.0
        });
        assert_eq!(
            extract_logical_screen_rect(&direct),
            Some(LogicalScreenRect {
                width: 1512.0,
                height: 982.0,
                origin_x: 0.0,
                origin_y: 0.0,
            })
        );

        let from_text = json!({
            "text": "Computer action: screenshot\nScreen details: {\"width\": 1728.0, \"height\": 1117.0, \"origin_x\": 100.0, \"origin_y\": 50.0}"
        });
        assert_eq!(
            extract_logical_screen_rect(&from_text),
            Some(LogicalScreenRect {
                width: 1728.0,
                height: 1117.0,
                origin_x: 100.0,
                origin_y: 50.0,
            })
        );
    }

    #[test]
    fn is_read_only_computer_action_distinguishes_reads_from_mutations() {
        for ro in [
            "screenshot",
            "computer_screenshot",
            "observe",
            "accessibility_snapshot",
            "list_windows",
            "list_apps",
            "get_position",
            "read_text",
            "find_text",
            "get_clipboard",
            "status",
        ] {
            assert!(
                is_read_only_computer_action(ro),
                "expected '{ro}' to be read-only"
            );
        }
        for mutating in [
            "click",
            "computer_click",
            "type_text",
            "drag",
            "hotkey",
            "press_key",
            "scroll",
            "set_clipboard",
            "copy_selection",
            "list_menus",
            "open_item",
            "quit_app",
            "close_window",
        ] {
            assert!(
                !is_read_only_computer_action(mutating),
                "expected '{mutating}' NOT to be read-only"
            );
        }
    }

    #[test]
    fn effective_timeout_honors_requested_duration_up_to_120s() {
        assert_eq!(effective_timeout(&json!({})), Duration::from_secs(30));
        assert_eq!(
            effective_timeout(&json!({"timeout_ms": 60_000})),
            Duration::from_secs(65)
        );
        assert_eq!(
            effective_timeout(&json!({"duration_ms": 90_000})),
            Duration::from_secs(95)
        );
        assert_eq!(
            effective_timeout(&json!({"timeout_ms": 500_000})),
            Duration::from_secs(120)
        );
    }

    static WORKER_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn computer_schema_and_persistent_worker_handle_status_and_zoom_validation() {
        let _test_guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let spec = ComputerTool.spec();
        let props = &spec.schema.parameters["properties"];
        for field in [
            "action",
            "x",
            "y",
            "start_x",
            "start_y",
            "end_x",
            "end_y",
            "region",
            "text",
            "value",
            "key",
            "keys",
            "delta_x",
            "delta_y",
            "app",
            "window",
            "window_action",
            "element_id",
            "element_action",
            "menu_path",
            "target",
            "duration_ms",
            "timeout_ms",
            "include_screenshot",
            "max_width",
            "params",
        ] {
            assert!(
                props.get(field).is_some(),
                "computer schema missing typed param '{field}'"
            );
        }
        let ctx = ToolContext::new(".");
        // Two consecutive calls reuse the same warm `--serve` worker without error
        let r1 = ComputerTool.execute(&ctx, json!({"action": "status"}));
        assert!(!r1.is_error, "computer status failed: {:?}", r1.payload);
        let r2 = ComputerTool.execute(
            &ctx,
            json!({"action": "zoom", "region": {"x": 0, "y": 0, "width": 0, "height": 100}}),
        );
        assert!(r2.is_error, "zoom with 0 width must fail cleanly");
        shutdown_computer_worker();
    }

    #[test]
    fn p2_36_materialize_private_helper_is_atomic_0600_and_concurrency_safe() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("runtime");
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let base_clone = base.clone();
                std::thread::spawn(move || {
                    let path = materialize_private_helper_in(&base_clone).unwrap();
                    let content = fs::read_to_string(&path).unwrap();
                    assert_eq!(content, COMPUTER_HELPER_PY);
                    path
                })
            })
            .collect();
        let paths: Vec<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for p in &paths[1..] {
            assert_eq!(p, &paths[0]);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths[0]).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "helper script must have 0o600 permissions");
        }
        let leftover_tmps: Vec<_> = fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftover_tmps.is_empty(),
            "no temp helper files should remain after atomic rename"
        );
    }

    #[test]
    fn p2_36_shutdown_computer_worker_clears_active_worker_and_is_idempotent() {
        let _test_guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = ToolContext::new(".");
        let r = ComputerTool.execute(&ctx, json!({"action": "status"}));
        assert!(!r.is_error, "computer status failed: {:?}", r.payload);
        assert!(
            worker_pool().lock().unwrap().is_some(),
            "worker should be active after status call"
        );
        shutdown_computer_worker();
        assert!(
            worker_pool().lock().unwrap().is_none(),
            "worker should be cleared after shutdown_computer_worker()"
        );
        // Second call is a clean no-op
        shutdown_computer_worker();
        assert!(worker_pool().lock().unwrap().is_none());
    }
}
