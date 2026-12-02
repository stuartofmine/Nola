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
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Mutex, OnceLock};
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
const DEFAULT_MAX_SCREENSHOT_WIDTH: u32 = 1280;

fn materialize_private_helper() -> Result<PathBuf, String> {
    let base = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(".nola/runtime");
    fs::create_dir_all(&base).map_err(|e| format!("failed to create helper dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
    }
    let hash = &sha256_hex(COMPUTER_HELPER_PY.as_bytes())[..12];
    let path = base.join(format!("computer_helper_{hash}.py"));
    if !path.is_file() {
        fs::write(&path, COMPUTER_HELPER_PY.as_bytes())
            .map_err(|e| format!("failed to write computer helper: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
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
fn load_and_scale_screenshot(path: &Path, max_width: u32) -> Option<(Vec<u8>, Value)> {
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
                        json!({
                            "original_width": orig_w,
                            "original_height": orig_h,
                            "image_width": img_w,
                            "image_height": img_h,
                            "scale_x": (orig_w as f64) / (img_w as f64),
                            "scale_y": (orig_h as f64) / (img_h as f64),
                            "resized": true
                        }),
                    ));
                }
            }
            let _ = fs::remove_file(&scaled_path);
        }
    }

    Some((
        orig_bytes,
        json!({
            "original_width": orig_w,
            "original_height": orig_h,
            "image_width": orig_w,
            "image_height": orig_h,
            "scale_x": 1.0,
            "scale_y": 1.0,
            "resized": false
        }),
    ))
}

struct ComputerWorker {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<Result<String, String>>,
    helper_path: PathBuf,
}

impl ComputerWorker {
    fn spawn(helper_path: &Path) -> Result<Self, String> {
        let mut cmd = Command::new("python3");
        cmd.arg(helper_path)
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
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
            helper_path: helper_path.to_path_buf(),
        })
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
        let mut line = request.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("computer worker write failed: {e}"))?;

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
                Ok(Ok(reply)) => return Ok(reply.trim().to_string()),
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("computer worker disconnected".into());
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

fn call_persistent_worker(
    helper_path: &Path,
    request: &Value,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<String, String> {
    let mut guard = worker_pool().lock().unwrap();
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
        Err(_) => {
            // Worker died unexpectedly -> restart once cleanly
            *guard = None;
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
                        "key": { "type": "string", "description": "Single key name for press_key (e.g. 'Enter', 'Tab', 'Escape')" },
                        "keys": { "type": "array", "items": { "type": "string" }, "description": "Key chord for hotkey (e.g. ['Command', 'c'])" },
                        "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "Mouse button (default 'left')" },
                        "clicks": { "type": "integer", "description": "Click count (1=single, 2=double)" },
                        "delta_x": { "type": "integer", "description": "Horizontal scroll delta" },
                        "delta_y": { "type": "integer", "description": "Vertical scroll delta" },
                        "app": { "type": "string", "description": "Target application name (e.g. 'Safari', 'Finder')" },
                        "window": { "type": "string", "description": "Target window title or substring" },
                        "query": { "type": "string", "description": "Accessibility/OCR search query" },
                        "element_id": { "type": "string", "description": "Element ID from accessibility_snapshot/observe" },
                        "role": { "type": "string", "description": "Optional AX role filter (e.g. 'AXButton', 'AXTextField')" },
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
        let request = json!({
            "action": helper_action,
            "args": params
        });

        let stdout = match call_persistent_worker(
            &helper,
            &request,
            Duration::from_secs(COMPUTER_TIMEOUT_SECS),
            ctx.cancel.as_deref(),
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

        let mut media = Vec::new();
        if let Some(sp) = shot_path.as_deref() {
            if sp.ends_with(".png") {
                if let Some((bytes, coord_space)) =
                    load_and_scale_screenshot(Path::new(sp), max_width)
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
    fn computer_schema_and_persistent_worker_handle_status_and_zoom_validation() {
        let spec = ComputerTool.spec();
        let props = &spec.schema.parameters["properties"];
        for field in [
            "action",
            "x",
            "y",
            "region",
            "text",
            "key",
            "keys",
            "app",
            "element_id",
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
    }
}
