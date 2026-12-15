// SPDX-License-Identifier: Apache-2.0
//! Managed Browser Automation (`browser` tool) & Chrome Native Bridge queue:
//! - Persistent native Rust RFC 6455 WebSocket CDP client (zero per-call Python subprocess overhead!)
//! - Stable interactive element Ref IDs (`ref="e1"`, `"e2"`, ...) traversing Shadow DOM & same-origin iframes
//! - Optional Set-of-Mark (`annotate: true`) visual bounding-box overlay on screenshots (zero DOM residue)
//! - Real browser input events via CDP `Input.dispatchMouseEvent`, `Input.insertText`, `DOM.setFileInputFiles`
//! - Coordinate fallback (`x`, `y`), `upload_file`, `handle_dialog`, `go_back`/`go_forward`/`reload`
//! - Navigation readiness waits (`wait_until: load|domcontentloaded|none`) + stealth `navigator.webdriver` init
//! - Optional persistent named profiles (`~/.nola/browser-profiles/<name>`, `0700`) for login reuse
//! - Strict URL scheme validation (`http`/`https` only — blocks `file://`, userinfo, non-loopback when offline)
//! - Cooperative cancellation (`ctx.cancel`) across both managed CDP and attached Chrome extension bridge

use std::collections::VecDeque;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use nola_types::{
    new_id, sha256_hex, CapabilityDomain, MediaAttachment, ToolExecutionResult, ToolSchema,
    ToolSpec, ToolTier,
};
use reqwest::blocking::Client;
use serde_json::{json, Value};
use url::{Host, Url};

use crate::process_util::{configure_process_group, kill_process_group};
use crate::{canonicalize_nearest_ancestor, path_within_workspace, ToolContext, ToolHandler};

const MAX_BRIDGE_ITEMS: usize = 256;
const MAX_CDP_BUFFERED_EVENTS: usize = 256;
const MAX_CONSOLE_ENTRIES: usize = 256;
const MAX_NETWORK_ENTRIES: usize = 512;
const MAX_DIALOG_ENTRIES: usize = 16;
const MAX_NETWORK_BODY_BYTES: usize = 64 * 1024;
const DEFAULT_CDP_OP_TIMEOUT: Duration = Duration::from_secs(20);

fn push_capped<T>(q: &mut VecDeque<T>, item: T, cap: usize) {
    while q.len() >= cap {
        q.pop_front();
    }
    q.push_back(item);
}

fn str_or<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn trimmed_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn trimmed_str_any<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| trimmed_str(v, k))
}

fn bool_or(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn u64_or(v: &Value, key: &str, default: u64) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(default)
}

fn loopback_http_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| e.to_string())
}

fn png_attachment(filename: &str, bytes: &[u8], pre_b64: Option<&str>) -> MediaAttachment {
    MediaAttachment {
        mime_type: "image/png".into(),
        filename: filename.into(),
        sha256: sha256_hex(bytes),
        raw_bytes_len: bytes.len(),
        bytes_base64: pre_b64.map(ToString::to_string).unwrap_or_else(|| B64.encode(bytes)),
    }
}

/// Returns true iff an environment variable name looks like a secret/credential
/// that should be scrubbed before spawning external helper subprocesses.
pub(crate) fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.ends_with("_API_KEY")
        || upper.ends_with("_TOKEN")
        || upper.ends_with("_SECRET")
        || upper.starts_with("ANTHROPIC_")
        || upper.starts_with("OPENAI_")
        || upper.starts_with("AWS_")
}

/// Only pass Chromium `--no-sandbox` when running as root (`geteuid() == 0`),
/// inside a container (`/.dockerenv`), or when `NOLA_BROWSER_NO_SANDBOX=1`.
pub(crate) fn should_pass_no_sandbox() -> bool {
    if let Ok(v) = std::env::var("NOLA_BROWSER_NO_SANDBOX") {
        if matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes") {
            return true;
        }
    }
    if Path::new("/.dockerenv").exists() {
        return true;
    }
    #[cfg(unix)]
    {
        if unsafe { libc::geteuid() } == 0 {
            return true;
        }
    }
    false
}

fn scrub_sensitive_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if let Some(s) = k.to_str() {
            if is_sensitive_env_key(s) {
                cmd.env_remove(s);
            }
        }
    }
}

/// Sanitize a persistent profile name to safe `[a-zA-Z0-9_-]{1,64}`.
pub(crate) fn sanitize_profile_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("browser profile name must be 1..=64 ASCII alphanumeric/'-'/'_' chars".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("browser profile name may only contain ASCII letters, digits, '-' or '_'".into());
    }
    Ok(trimmed.to_string())
}

/// Queue backing the Chrome native-messaging host (`/api/native-browser/host/poll` & `/result`).
#[derive(Default)]
pub struct NativeBrowserBridge {
    pending: Mutex<VecDeque<Value>>,
    results: Mutex<VecDeque<(String, Value)>>,
    last_host_poll_ms: Mutex<Option<i64>>,
}

impl NativeBrowserBridge {
    pub fn enqueue(&self, command: Value) -> String {
        let id = new_id();
        let envelope = match command {
            Value::Object(mut map) => {
                map.insert("id".into(), Value::String(id.clone()));
                map.insert("command_id".into(), Value::String(id.clone()));

                let mut args_obj = match map.remove("args") {
                    Some(Value::Object(existing)) => existing,
                    _ => {
                        let mut extracted = serde_json::Map::new();
                        let top_keys: Vec<String> = map
                            .keys()
                            .filter(|k| {
                                !matches!(
                                    k.as_str(),
                                    "id" | "command_id" | "action" | "target" | "args"
                                )
                            })
                            .cloned()
                            .collect();
                        for k in top_keys {
                            if let Some(v) = map.get(&k).cloned() {
                                extracted.insert(k, v);
                            }
                        }
                        extracted
                    }
                };
                if !args_obj
                    .get("nola_owner_id")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    let owner = map
                        .get("nola_owner_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("nola-default")
                        .to_string();
                    args_obj.insert("nola_owner_id".into(), Value::String(owner));
                }
                map.insert("args".into(), Value::Object(args_obj));
                Value::Object(map)
            }
            other => json!({
                "id": id,
                "command_id": id,
                "args": { "nola_owner_id": "nola-default" },
                "payload": other
            }),
        };
        let mut q = self.pending.lock().unwrap();
        push_capped(&mut q, envelope, MAX_BRIDGE_ITEMS);
        id
    }

    /// Alias for `enqueue` that also waits up to `timeout` for the attached browser host to reply.
    pub fn queue_command(&self, command: Value, timeout: Duration) -> Result<Value, String> {
        self.queue_command_cancellable(command, timeout, None)
    }

    /// Enqueue a browser command and wait up to `timeout` for a reply, aborting immediately
    /// when `cancel` is signalled.
    pub fn queue_command_cancellable(
        &self,
        command: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("attached browser bridge cancelled".into());
        }
        let id = self.enqueue(command);
        let deadline = Instant::now() + timeout;
        let remove_pending = || {
            self.pending
                .lock()
                .unwrap()
                .retain(|item| str_or(item, "command_id", "") != id);
        };
        loop {
            if let Some(res) = self.take_result(&id) {
                return Ok(res);
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                remove_pending();
                return Err(format!("attached browser bridge cancelled while waiting for command {id}"));
            }
            if Instant::now() >= deadline {
                remove_pending();
                return Err(format!(
                    "attached browser bridge timed out after {}ms waiting for command {id}",
                    timeout.as_millis()
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn poll_next(&self) -> Option<Value> {
        *self.last_host_poll_ms.lock().unwrap() = Some(nola_types::now_ms());
        self.pending.lock().unwrap().pop_front()
    }

    pub fn submit_result(&self, command_id: String, result: Value) {
        let mut r = self.results.lock().unwrap();
        if let Some(pos) = r.iter().position(|(k, _)| k == &command_id) {
            r.remove(pos);
        }
        push_capped(&mut r, (command_id, result), MAX_BRIDGE_ITEMS);
    }

    pub fn take_result(&self, command_id: &str) -> Option<Value> {
        let mut r = self.results.lock().unwrap();
        r.iter()
            .position(|(k, _)| k == command_id)
            .and_then(|pos| r.remove(pos))
            .map(|(_, v)| v)
    }

    pub fn is_locally_connected(&self) -> bool {
        self.last_host_poll_ms
            .lock()
            .unwrap()
            .map(|t| nola_types::now_ms().saturating_sub(t) < 30_000)
            .unwrap_or(false)
    }

    pub fn status(&self) -> Value {
        let last = *self.last_host_poll_ms.lock().unwrap();
        let connected = last
            .map(|t| nola_types::now_ms().saturating_sub(t) < 30_000)
            .unwrap_or(false);
        json!({
            "connected": connected,
            "pending_commands": self.pending.lock().unwrap().len(),
            "last_poll_ms": last
        })
    }
}

fn remote_native_browser_config() -> Option<(String, Option<String>)> {
    let raw_url = std::env::var("NOLA_NATIVE_BROWSER_SERVER_URL").ok()?;
    let base = raw_url.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return None;
    }
    let token = std::env::var("NOLA_NATIVE_BROWSER_TOKEN")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    Some((base, token))
}

fn attached_bridge_unavailable_error(detail: Option<&str>) -> String {
    let prefix = detail
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|d| format!("Attached Chrome browser bridge is not connected ({d}). "))
        .unwrap_or_else(|| "Attached Chrome browser bridge is not connected. ".to_string());
    format!(
        "{prefix}STOP and guide the user in their language to complete setup: \
        (1) if Google Chrome is not installed, provide the official Chrome download link (https://www.google.com/chrome/); \
        (2) if Chrome is installed, provide the Chrome Web Store link for 'Nola Native Browser Bridge' \
        (https://chromewebstore.google.com/detail/nola-native-browser-bridge/jehlokkgfkkahdepoanebeonapkdbbic) \
        and instruct them to install or enable it in Chrome (it connects automatically once enabled — no extra setup in Nola Settings is required) and reply to continue. \
        Do NOT silently fall back to browser(target=\"managed\") (isolated unauthenticated Chromium) or the 'computer' tool \
        when target=\"attached\" was requested; only use target=\"managed\" if the user explicitly asks to browse without their Chrome login."
    )
}

fn query_remote_native_browser_status(base_url: &str, token: Option<&str>) -> Result<Value, String> {
    let client = loopback_http_client(3)?;
    let mut req = client.get(format!("{base_url}/api/native-browser/status"));
    if let Some(tok) = token {
        req = req.header("X-Nola-Native-Browser-Token", tok);
    }
    let resp = req
        .send()
        .map_err(|e| format!("failed to reach native browser server: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .map_err(|e| format!("invalid native browser status response ({status}): {e}"))?;
    if !status.is_success() {
        let msg = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("native browser status request failed");
        return Err(format!("{msg} (HTTP {})", status.as_u16()));
    }
    Ok(body)
}

fn send_remote_native_browser_command(
    base_url: &str,
    token: Option<&str>,
    operation: &str,
    cmd: &Value,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Value, String> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err("attached browser bridge cancelled".into());
    }
    let mut args_obj = serde_json::Map::new();
    if let Some(map) = cmd.as_object() {
        for (k, v) in map {
            if !matches!(k.as_str(), "id" | "command_id" | "action" | "target" | "args") {
                args_obj.insert(k.clone(), v.clone());
            }
        }
    }
    let timeout_secs = timeout.as_secs().clamp(1, 30);
    let payload = json!({
        "action": operation,
        "args": Value::Object(args_obj),
        "timeout_sec": timeout_secs
    });
    let client = loopback_http_client(timeout_secs.saturating_add(5))?;
    let mut req = client
        .post(format!("{base_url}/api/native-browser/command"))
        .json(&payload);
    if let Some(tok) = token {
        req = req.header("X-Nola-Native-Browser-Token", tok);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let res = req.send();
        let _ = tx.send(res);
    });
    let resp = loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("attached browser bridge cancelled".into());
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(resp)) => break resp,
            Ok(Err(e)) => return Err(attached_bridge_unavailable_error(Some(&e.to_string()))),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(attached_bridge_unavailable_error(Some(
                    "remote browser request worker terminated",
                )));
            }
        }
    };
    let status = resp.status();
    let body: Value = resp
        .json()
        .map_err(|e| format!("invalid native browser command response ({status}): {e}"))?;
    let disconnected = status.as_u16() == 503
        || body.get("code").and_then(Value::as_str) == Some("chrome_extension_not_connected");
    if disconnected {
        let detail = body.get("error").and_then(Value::as_str);
        return Err(attached_bridge_unavailable_error(detail));
    }
    if !status.is_success() {
        let msg = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("native browser command failed");
        return Err(format!("{msg} (HTTP {})", status.as_u16()));
    }
    Ok(body)
}

// ============================================================================
// Per-Domain CDP Event Ring Buffers (Console/Exceptions, Network, Dialogs)
// ============================================================================

#[derive(Debug, Clone)]
struct NetworkRecord {
    request_id: String,
    url: String,
    method: String,
    resource_type: String,
    status: Option<u16>,
    status_text: Option<String>,
    failed: bool,
    error_text: Option<String>,
    started_ts: f64,
    duration_ms: Option<f64>,
    mime_type: Option<String>,
    request_headers: Value,
    response_headers: Value,
    finished: bool,
}

impl NetworkRecord {
    fn to_json(&self) -> Value {
        json!({
            "request_id": self.request_id,
            "url": self.url,
            "method": self.method,
            "resource_type": self.resource_type,
            "status": self.status,
            "status_text": self.status_text,
            "failed": self.failed,
            "error_text": self.error_text,
            "started_ts": self.started_ts,
            "duration_ms": self.duration_ms.map(|d| (d * 100.0).round() / 100.0),
            "mime_type": self.mime_type,
            "finished": self.finished,
            "request_headers": self.request_headers,
            "response_headers": self.response_headers
        })
    }
}

fn normalize_console_level(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "warning" | "warn" => "warn".into(),
        "error" | "assert" => "error".into(),
        "exception" => "exception".into(),
        other if !other.is_empty() => other.to_string(),
        _ => "log".into(),
    }
}

fn format_cdp_remote_arg(arg: &Value) -> String {
    if let Some(val) = arg.get("value") {
        return match val {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    if let Some(preview) = arg.get("preview") {
        if let Some(props) = preview.get("properties").and_then(|v| v.as_array()) {
            let parts: Vec<String> = props
                .iter()
                .take(16)
                .map(|p| {
                    let k = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let v = p
                        .get("value")
                        .and_then(|v| v.as_str())
                        .or_else(|| p.get("type").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    format!("{k}: {v}")
                })
                .collect();
            if !parts.is_empty() {
                let desc = preview
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if desc.is_empty() || desc == "Object" {
                    return format!("{{{}}}", parts.join(", "));
                }
                return format!("{desc} {{{}}}", parts.join(", "));
            }
        }
    }
    if let Some(desc) = arg.get("description").and_then(|v| v.as_str()) {
        return desc.to_string();
    }
    if let Some(unser) = arg.get("unserializableValue").and_then(|v| v.as_str()) {
        return unser.to_string();
    }
    arg.get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn format_cdp_stack_frames(stack_trace: Option<&Value>) -> (String, Option<i64>, Option<i64>, Vec<Value>) {
    let Some(frames) = stack_trace
        .and_then(|st| st.get("callFrames"))
        .and_then(|v| v.as_array())
    else {
        return (String::new(), None, None, Vec::new());
    };
    let mut url = String::new();
    let mut line = None;
    let mut col = None;
    let mut out = Vec::new();
    for (idx, f) in frames.iter().take(10).enumerate() {
        let f_url = f.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let f_line = f.get("lineNumber").and_then(|v| v.as_i64());
        let f_col = f.get("columnNumber").and_then(|v| v.as_i64());
        let f_fn = f
            .get("functionName")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if idx == 0 {
            url = f_url.clone();
            line = f_line;
            col = f_col;
        }
        out.push(json!({
            "function": f_fn,
            "url": f_url,
            "line": f_line,
            "column": f_col
        }));
    }
    (url, line, col, out)
}

#[derive(Default)]
struct CdpEventBuffers {
    events: VecDeque<Value>,
    console_entries: VecDeque<Value>,
    network_entries: VecDeque<NetworkRecord>,
    dialogs: VecDeque<Value>,
}

impl CdpEventBuffers {
    fn find_network_mut(&mut self, req_id: &str) -> Option<&mut NetworkRecord> {
        (!req_id.is_empty()).then(|| {
            self.network_entries
                .iter_mut()
                .rev()
                .find(|r| r.request_id == req_id)
        })?
    }

    fn record_duration(rec: &mut NetworkRecord, ts: Option<f64>) {
        if let Some(t) = ts {
            if rec.started_ts > 0.0 {
                rec.duration_ms = Some(((t - rec.started_ts) * 1000.0).max(0.0));
            }
        }
    }

    fn query_ring<T>(
        ring: &mut VecDeque<T>,
        limit: usize,
        clear: bool,
        mut filter_map: impl FnMut(&T) -> Option<Value>,
    ) -> (Vec<Value>, usize) {
        let total = ring.len();
        let mut matched: Vec<Value> = ring.iter().filter_map(&mut filter_map).collect();
        if matched.len() > limit {
            matched = matched.split_off(matched.len() - limit);
        }
        if clear {
            ring.clear();
        }
        (matched, total)
    }

    fn push_event(&mut self, ev: Value) {
        let method = str_or(&ev, "method", "");
        let p = ev.get("params").unwrap_or(&Value::Null);
        match method {
            "Runtime.consoleAPICalled" => {
                let args_txt = p
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(format_cdp_remote_arg).collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let (url, line, column, stack) = format_cdp_stack_frames(p.get("stackTrace"));
                push_capped(
                    &mut self.console_entries,
                    json!({
                        "source": "cdp_runtime",
                        "level": normalize_console_level(str_or(p, "type", "log")),
                        "text": args_txt.chars().take(2000).collect::<String>(),
                        "url": url,
                        "line": line,
                        "column": column,
                        "stack": stack,
                        "timestamp": p.get("timestamp")
                    }),
                    MAX_CONSOLE_ENTRIES,
                );
            }
            "Log.entryAdded" => {
                if let Some(ent) = p.get("entry") {
                    let (stack_url, stack_line, stack_col, stack) =
                        format_cdp_stack_frames(ent.get("stackTrace"));
                    let url = trimmed_str(ent, "url").map(ToString::to_string).unwrap_or(stack_url);
                    push_capped(
                        &mut self.console_entries,
                        json!({
                            "source": "cdp_log",
                            "level": normalize_console_level(str_or(ent, "level", "info")),
                            "text": str_or(ent, "text", "").chars().take(2000).collect::<String>(),
                            "url": url,
                            "line": ent.get("lineNumber").and_then(Value::as_i64).or(stack_line),
                            "column": stack_col,
                            "stack": stack,
                            "timestamp": ent.get("timestamp")
                        }),
                        MAX_CONSOLE_ENTRIES,
                    );
                }
            }
            "Runtime.exceptionThrown" => {
                let details = p.get("exceptionDetails").unwrap_or(&Value::Null);
                let (stack_url, stack_line, stack_col, stack) =
                    format_cdp_stack_frames(details.get("stackTrace"));
                let text = str_or(details, "text", "Uncaught exception");
                let description = details
                    .pointer("/exception/description")
                    .and_then(Value::as_str)
                    .or_else(|| details.pointer("/exception/value").and_then(Value::as_str))
                    .unwrap_or(text);
                let url = trimmed_str(details, "url").map(ToString::to_string).unwrap_or(stack_url);
                push_capped(
                    &mut self.console_entries,
                    json!({
                        "source": "cdp_exception",
                        "level": "exception",
                        "text": text.chars().take(1000).collect::<String>(),
                        "description": description.chars().take(2000).collect::<String>(),
                        "url": url,
                        "line": details.get("lineNumber").and_then(Value::as_i64).or(stack_line),
                        "column": details.get("columnNumber").and_then(Value::as_i64).or(stack_col),
                        "stack": stack,
                        "timestamp": p.get("timestamp")
                    }),
                    MAX_CONSOLE_ENTRIES,
                );
            }
            "Network.requestWillBeSent" => {
                let req_id = str_or(p, "requestId", "").to_string();
                let rq = p.get("request").unwrap_or(&Value::Null);
                let url = str_or(rq, "url", "").to_string();
                let method_str = str_or(rq, "method", "GET").to_string();
                let resource_type = str_or(p, "type", "Other").to_string();
                let started_ts = p.get("timestamp").and_then(Value::as_f64).unwrap_or(0.0);
                let req_headers = rq.get("headers").cloned().unwrap_or_else(|| json!({}));
                if let Some(existing) = self.find_network_mut(&req_id) {
                    existing.url = url;
                    existing.method = method_str;
                    if !resource_type.is_empty() {
                        existing.resource_type = resource_type;
                    }
                    existing.request_headers = req_headers;
                    return;
                }
                push_capped(
                    &mut self.network_entries,
                    NetworkRecord {
                        request_id: req_id,
                        url,
                        method: method_str,
                        resource_type,
                        status: None,
                        status_text: None,
                        failed: false,
                        error_text: None,
                        started_ts,
                        duration_ms: None,
                        mime_type: None,
                        request_headers: req_headers,
                        response_headers: json!({}),
                        finished: false,
                    },
                    MAX_NETWORK_ENTRIES,
                );
            }
            "Network.responseReceived" => {
                let req_id = str_or(p, "requestId", "");
                let rs = p.get("response").unwrap_or(&Value::Null);
                let status = rs.get("status").and_then(Value::as_u64).map(|s| s.min(u16::MAX as u64) as u16);
                let status_text = rs.get("statusText").and_then(Value::as_str).map(ToString::to_string);
                let mime_type = rs.get("mimeType").and_then(Value::as_str).map(ToString::to_string);
                let resp_headers = rs.get("headers").cloned().unwrap_or_else(|| json!({}));
                let resource_type = str_or(p, "type", "").to_string();
                let ts = p.get("timestamp").and_then(Value::as_f64);

                if let Some(rec) = self.find_network_mut(req_id) {
                    rec.status = status;
                    rec.status_text = status_text;
                    rec.mime_type = mime_type;
                    rec.response_headers = resp_headers;
                    if !resource_type.is_empty() {
                        rec.resource_type = resource_type;
                    }
                    Self::record_duration(rec, ts);
                } else {
                    push_capped(
                        &mut self.network_entries,
                        NetworkRecord {
                            request_id: req_id.to_string(),
                            url: str_or(rs, "url", "").to_string(),
                            method: String::new(),
                            resource_type: if resource_type.is_empty() { "Other".into() } else { resource_type },
                            status,
                            status_text,
                            failed: false,
                            error_text: None,
                            started_ts: ts.unwrap_or(0.0),
                            duration_ms: None,
                            mime_type,
                            request_headers: json!({}),
                            response_headers: resp_headers,
                            finished: false,
                        },
                        MAX_NETWORK_ENTRIES,
                    );
                }
            }
            "Network.loadingFinished" => {
                let req_id = str_or(p, "requestId", "");
                let ts = p.get("timestamp").and_then(Value::as_f64);
                if let Some(rec) = self.find_network_mut(req_id) {
                    rec.finished = true;
                    Self::record_duration(rec, ts);
                }
            }
            "Network.loadingFailed" => {
                let req_id = str_or(p, "requestId", "");
                let err_text = str_or(p, "errorText", "loading failed").to_string();
                let ts = p.get("timestamp").and_then(Value::as_f64);
                let resource_type = str_or(p, "type", "Other").to_string();
                if let Some(rec) = self.find_network_mut(req_id) {
                    rec.failed = true;
                    rec.finished = true;
                    rec.error_text = Some(err_text);
                    Self::record_duration(rec, ts);
                } else {
                    push_capped(
                        &mut self.network_entries,
                        NetworkRecord {
                            request_id: req_id.to_string(),
                            url: String::new(),
                            method: String::new(),
                            resource_type,
                            status: None,
                            status_text: None,
                            failed: true,
                            error_text: Some(err_text),
                            started_ts: ts.unwrap_or(0.0),
                            duration_ms: None,
                            mime_type: None,
                            request_headers: json!({}),
                            response_headers: json!({}),
                            finished: true,
                        },
                        MAX_NETWORK_ENTRIES,
                    );
                }
            }
            "Page.javascriptDialogOpening" => {
                push_capped(
                    &mut self.dialogs,
                    json!({
                        "type": str_or(p, "type", "alert"),
                        "message": str_or(p, "message", ""),
                        "default_prompt": str_or(p, "defaultPrompt", ""),
                        "url": str_or(p, "url", ""),
                        "timestamp_ms": nola_types::now_ms()
                    }),
                    MAX_DIALOG_ENTRIES,
                );
            }
            _ => push_capped(&mut self.events, ev, MAX_CDP_BUFFERED_EVENTS),
        }
    }

    fn query_console(
        &mut self,
        level: Option<&str>,
        filter: Option<&str>,
        limit: usize,
        clear: bool,
    ) -> (Vec<Value>, usize) {
        let level_norm = level.map(normalize_console_level);
        let filter_lc = filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        Self::query_ring(&mut self.console_entries, limit, clear, |entry| {
            if let Some(ref want_lvl) = level_norm {
                if !str_or(entry, "level", "").eq_ignore_ascii_case(want_lvl) {
                    return None;
                }
            }
            if let Some(ref sub) = filter_lc {
                let any_hit = ["text", "description", "url"]
                    .iter()
                    .any(|k| str_or(entry, k, "").to_ascii_lowercase().contains(sub));
                if !any_hit {
                    return None;
                }
            }
            Some(entry.clone())
        })
    }

    fn query_network(
        &mut self,
        failed_only: bool,
        min_status: Option<u16>,
        url_filter: Option<&str>,
        method_filter: Option<&str>,
        resource_type_filter: Option<&str>,
        limit: usize,
        clear: bool,
    ) -> (Vec<Value>, usize) {
        let url_lc = url_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        let method_uc = method_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_uppercase);
        let rtype_lc = resource_type_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        Self::query_ring(&mut self.network_entries, limit, clear, |rec| {
            if failed_only && !(rec.failed || rec.status.is_some_and(|s| s >= 400)) {
                return None;
            }
            if min_status.is_some_and(|ms| !rec.status.is_some_and(|s| s >= ms)) {
                return None;
            }
            if url_lc.as_ref().is_some_and(|sub| !rec.url.to_ascii_lowercase().contains(sub)) {
                return None;
            }
            if method_uc.as_ref().is_some_and(|m| !rec.method.eq_ignore_ascii_case(m)) {
                return None;
            }
            if rtype_lc.as_ref().is_some_and(|rt| !rec.resource_type.eq_ignore_ascii_case(rt)) {
                return None;
            }
            Some(rec.to_json())
        })
    }

    fn in_flight_network_count(&self) -> usize {
        self.network_entries
            .iter()
            .filter(|r| !r.finished && !r.failed)
            .count()
    }
}

// ============================================================================
// Persistent Native Rust RFC 6455 CDP WebSocket Client
// ============================================================================

const MAX_CDP_MSG_BYTES: usize = 64 * 1024 * 1024;
const CDP_RX_COMPACT_THRESHOLD: usize = 65_536;

struct CdpSocket {
    ws_url: String,
    stream: TcpStream,
    rx_buf: Vec<u8>,
    rx_pos: usize,
    next_id: u64,
    mask_seed: u64,
    buffers: CdpEventBuffers,
    stealth_installed: bool,
}

impl CdpSocket {
    fn connect_raw(ws_url: &str) -> Result<Self, String> {
        let parsed = Url::parse(ws_url).map_err(|e| format!("invalid CDP ws url: {e}"))?;
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        let port = parsed.port().unwrap_or(80);
        let path_q = match parsed.query() {
            Some(q) => format!("{}?{q}", parsed.path()),
            None => parsed.path().to_string(),
        };

        let mut stream = TcpStream::connect((host, port))
            .map_err(|e| format!("CDP TCP connect to {host}:{port} failed: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let raw_key = format!("nola-{}-{}", nola_types::now_ms(), new_id());
        let ws_key = B64.encode(&raw_key.as_bytes()[..16.min(raw_key.len())]);
        let req = format!(
            "GET {path_q} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("CDP handshake write failed: {e}"))?;

        let mut resp = Vec::with_capacity(512);
        let mut chunk = [0u8; 2048];
        let split_pos = loop {
            let n = stream
                .read(&mut chunk)
                .map_err(|e| format!("CDP handshake read failed: {e}"))?;
            if n == 0 {
                return Err("CDP websocket upgrade closed prematurely".into());
            }
            resp.extend_from_slice(&chunk[..n]);
            if let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if resp.len() > 32 * 1024 {
                return Err("CDP handshake response header too large".into());
            }
        };
        let header_str = String::from_utf8_lossy(&resp[..split_pos]);
        let first_line = header_str.lines().next().unwrap_or("");
        if !first_line.contains(" 101 ") {
            return Err(format!("CDP websocket upgrade rejected: {first_line}"));
        }
        let leftover = resp[split_pos + 4..].to_vec();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));

        Ok(Self {
            ws_url: ws_url.to_string(),
            stream,
            rx_buf: leftover,
            rx_pos: 0,
            next_id: 0,
            mask_seed: (nola_types::now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A,
            buffers: CdpEventBuffers::default(),
            stealth_installed: false,
        })
    }

    fn connect(ws_url: &str) -> Result<Self, String> {
        let mut sock = Self::connect_raw(ws_url)?;
        // Enable baseline domains once on connect so console/network/dialog events buffer persistently!
        let _ = sock.send_cmd("Page.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Runtime.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Log.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Network.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
            None,
            Duration::from_secs(3),
        );
        if !sock.stealth_installed {
            let _ = sock.send_cmd(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({
                    "source": "try{Object.defineProperty(navigator,'webdriver',{get:()=>undefined});}catch(_){}"
                }),
                None,
                Duration::from_secs(3),
            );
            sock.stealth_installed = true;
        }
        Ok(sock)
    }

    fn next_mask(&mut self) -> [u8; 4] {
        // xorshift64* for fast RFC 6455 client masking keys
        let mut x = self.mask_seed | 1;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.mask_seed = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        [(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8]
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mask = self.next_mask();
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len < 65536 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("CDP ws write failed: {e}"))
    }

    fn recv_exact(
        &mut self,
        n: usize,
        deadline: Instant,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<u8>, String> {
        let mut tmp = [0u8; 8192];
        while self.rx_buf.len().saturating_sub(self.rx_pos) < n {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("browser CDP operation cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("browser CDP operation timed out".into());
            }
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err("CDP websocket closed by peer".into()),
                Ok(read_n) => self.rx_buf.extend_from_slice(&tmp[..read_n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(e) => return Err(format!("CDP ws read failed: {e}")),
            }
        }
        let start = self.rx_pos;
        let end = start + n;
        let out = self.rx_buf[start..end].to_vec();
        self.rx_pos = end;
        if self.rx_pos == self.rx_buf.len() {
            self.rx_buf.clear();
            self.rx_pos = 0;
        } else if self.rx_pos >= CDP_RX_COMPACT_THRESHOLD {
            self.rx_buf.drain(..self.rx_pos);
            self.rx_pos = 0;
        }
        Ok(out)
    }

    fn recv_message(
        &mut self,
        deadline: Instant,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        self.recv_message_with_limit(deadline, cancel, MAX_CDP_MSG_BYTES)
    }

    fn recv_message_with_limit(
        &mut self,
        deadline: Instant,
        cancel: Option<&AtomicBool>,
        max_msg_bytes: usize,
    ) -> Result<Value, String> {
        let mut fragments = Vec::new();
        let mut in_text = false;
        loop {
            let hdr = self.recv_exact(2, deadline, cancel)?;
            let fin = (hdr[0] & 0x80) != 0;
            let op = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7f) as usize;
            if len == 126 {
                let ext = self.recv_exact(2, deadline, cancel)?;
                len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
            } else if len == 127 {
                let ext = self.recv_exact(8, deadline, cancel)?;
                let raw_len = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
                if raw_len > max_msg_bytes as u64 {
                    return Err(format!("CDP websocket frame too large ({raw_len} bytes)"));
                }
                len = raw_len as usize;
            }
            if len > max_msg_bytes {
                return Err(format!("CDP websocket frame too large ({len} bytes)"));
            }
            if op == 0 && in_text && fragments.len().saturating_add(len) > max_msg_bytes {
                return Err(format!(
                    "CDP websocket fragmented message exceeds {max_msg_bytes} bytes"
                ));
            }
            let mask_key = if masked {
                let m = self.recv_exact(4, deadline, cancel)?;
                Some([m[0], m[1], m[2], m[3]])
            } else {
                None
            };
            let mut payload = self.recv_exact(len, deadline, cancel)?;
            if let Some(m) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            match op {
                9 => {
                    // PING -> PONG
                    let _ = self.send_frame(10, &payload);
                    continue;
                }
                10 => continue, // PONG
                8 => return Err("CDP websocket closed by remote".into()),
                1 => {
                    fragments = payload;
                    in_text = true;
                }
                0 if in_text => {
                    if fragments.len().saturating_add(payload.len()) > max_msg_bytes {
                        return Err(format!(
                            "CDP websocket fragmented message exceeds {max_msg_bytes} bytes"
                        ));
                    }
                    fragments.extend_from_slice(&payload);
                }
                _ => continue,
            }
            if fin && in_text {
                let text = String::from_utf8_lossy(&fragments);
                return serde_json::from_str(&text)
                    .map_err(|e| format!("invalid CDP JSON frame: {e}"));
            }
        }
    }

    fn push_event(&mut self, ev: Value) {
        self.buffers.push_event(ev);
    }

    fn send_cmd(
        &mut self,
        method: &str,
        params: Value,
        cancel: Option<&AtomicBool>,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({
            "id": id,
            "method": method,
            "params": params
        });
        let raw = serde_json::to_vec(&msg).map_err(|e| e.to_string())?;
        self.send_frame(1, &raw)?;
        let deadline = Instant::now() + timeout;
        loop {
            let incoming = self.recv_message(deadline, cancel)?;
            if incoming.get("id").is_none() && incoming.get("method").is_some() {
                self.push_event(incoming);
                continue;
            }
            if incoming.get("id").and_then(|v| v.as_u64()) == Some(id) {
                if let Some(err) = incoming.get("error") {
                    return Err(format!("CDP {method} error: {err}"));
                }
                let res = incoming.get("result").cloned().unwrap_or_else(|| json!({}));
                if let Some(exc) = res.get("exceptionDetails") {
                    return Err(format!("JS exception in {method}: {exc}"));
                }
                return Ok(res);
            }
        }
    }

    fn drain_events(&mut self, duration: Duration, cancel: Option<&AtomicBool>) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break;
            }
            match self.recv_message(deadline, cancel) {
                Ok(ev) => {
                    if ev.get("id").is_none() && ev.get("method").is_some() {
                        self.push_event(ev);
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn cdp(
        &mut self,
        method: &str,
        params: Value,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        self.send_cmd(method, params, cancel, DEFAULT_CDP_OP_TIMEOUT)
    }

    fn eval_value(
        &mut self,
        expression: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let res = self.cdp(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true
            }),
            cancel,
        )?;
        if let Some(exception) = res.get("exceptionDetails") {
            let message = exception.pointer("/exception/description")
                .and_then(Value::as_str)
                .unwrap_or_else(|| str_or(exception, "text", "JavaScript evaluation failed"));
            return Err(format!("page evaluation: {}", truncate_utf8_bytes(message, 512).0));
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    fn eval_str(&mut self, expression: &str, cancel: Option<&AtomicBool>) -> String {
        self.eval_value(expression, cancel)
            .ok()
            .and_then(|v| v.as_str().map(ToString::to_string))
            .unwrap_or_default()
    }

    fn dispatch_click(
        &mut self,
        x: f64,
        y: f64,
        button: &str,
        click_count: i64,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        let button_mask: i64 = match button {
            "right" => 2,
            "middle" => 4,
            _ => 1,
        };
        self.cdp(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseMoved", "x": x, "y": y, "buttons": 0}),
            cancel,
        )?;
        self.cdp(
            "Input.dispatchMouseEvent",
            json!({"type": "mousePressed", "x": x, "y": y, "button": button, "buttons": button_mask, "clickCount": click_count}),
            cancel,
        )?;
        self.cdp(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseReleased", "x": x, "y": y, "button": button, "buttons": 0, "clickCount": click_count}),
            cancel,
        )?;
        Ok(())
    }

    fn dispatch_key(
        &mut self,
        spec: &KeySpec,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        let mut down = json!({
            "type": "keyDown",
            "key": spec.key,
            "code": spec.code,
            "windowsVirtualKeyCode": spec.vk,
            "nativeVirtualKeyCode": spec.vk,
            "modifiers": spec.modifiers
        });
        if let Some(ref txt) = spec.text {
            down["text"] = json!(txt);
            down["unmodifiedText"] = json!(txt);
        }
        let up = json!({
            "type": "keyUp",
            "key": spec.key,
            "code": spec.code,
            "windowsVirtualKeyCode": spec.vk,
            "nativeVirtualKeyCode": spec.vk,
            "modifiers": spec.modifiers
        });
        self.cdp("Input.dispatchKeyEvent", down, cancel)?;
        self.cdp("Input.dispatchKeyEvent", up, cancel)?;
        Ok(())
    }

    /// Resolve element center coordinates; returns `Ok(Ok(info))` if found,
    /// `Ok(Err(not_found_payload))` if not found, or `Err(transport_error)`.
    fn resolve_center(
        &mut self,
        ref_id: Option<&str>,
        selector: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Result<Value, Value>, String> {
        // Retry only the preflight, never the input event. A stale ref must not
        // silently retarget a replacement element.
        let script = resolve_center_js(ref_id, selector);
        let deadline = Instant::now() + Duration::from_millis(1200);
        loop {
            let info = self.eval_value(&script, cancel)?;
            if info.get("ok") == Some(&Value::Bool(true)) {
                return Ok(Ok(info));
            }
            if Instant::now() >= deadline || ref_id.is_some() || selector.is_none() {
                return Ok(Err(info));
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

// ============================================================================
// JS Helpers: Ref ID Scanner (Shadow DOM + Same-Origin iframe) & SoM Overlay
// ============================================================================

// Reserve a disjoint ID range for each scan, even after a navigation or tab switch.
// Existing nodes keep their IDs via a WeakMap, without retaining discarded subtrees.
fn snapshot_script() -> String {
    static NEXT_REF: AtomicU64 = AtomicU64::new(1);
    let base = NEXT_REF.fetch_add(150, Ordering::Relaxed);
    SNAPSHOT_AND_INDEX_JS.replace("__REF_BASE__", &base.to_string())
}

/// Scans visible interactive elements across document + open Shadow DOM + same-origin iframes,
/// populates `window.__nolaRefs = { e1: el, ... }`, and returns a compact structured snapshot.
const SCROLL_JS: &str = include_str!("../../../apps/web/native_browser/extension/scroll.js");
const SNAPSHOT_AND_INDEX_JS: &str = concat!(
    "(() => {\n",
    include_str!("../../../apps/web/native_browser/extension/page-state.js"),
    r#"
    const MAX_REFS = 80;
    const refs = Object.create(null);
    const ids = window.__nolaNodeIds ??= new WeakMap();
    let nextRef = __REF_BASE__;
    const elements = [];
    let counter = 0;
    const encoder = new TextEncoder();
    let available = 13400;
    let truncated = false;
    let viewportPass = true;

    function isInteractive(el) {
        if (!el || el.nodeType !== 1) return false;
        const tag = el.tagName.toLowerCase();
        if (['a','button','input','textarea','select','summary','option'].includes(tag)) return true;
        if (el.isContentEditable) return true;
        const role = (el.getAttribute('role') || '').toLowerCase();
        if (['button','link','textbox','searchbox','checkbox','radio','switch','combobox','listbox','option','tab','menuitem','slider','spinbutton'].includes(role)) return true;
        if (el.hasAttribute('onclick') || (el.hasAttribute('tabindex') && el.getAttribute('tabindex') !== '-1')) return true;
        return false;
    }

    function isVisible(el, rect) {
        if (!rect || (rect.width < 2 && rect.height < 2)) return false;
        const win = el.ownerDocument?.defaultView || window;
        const cs = win.getComputedStyle(el);
        if (!cs || cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') === 0) return false;
        return true;
    }

    function labelFor(el) {
        const aria = el.getAttribute('aria-label') || el.getAttribute('title') || el.getAttribute('placeholder');
        if (aria && aria.trim()) return aria.trim().slice(0, 80);
        if (el.id && el.ownerDocument) {
            try {
                const lbl = el.ownerDocument.querySelector(`label[for="${CSS.escape(el.id)}"]`);
                if (lbl && lbl.innerText && lbl.innerText.trim()) return lbl.innerText.trim().slice(0, 80);
            } catch (_) {}
        }
        if (el.type === 'password') return '';
        const txt = (el.innerText || el.textContent || el.value || '').replace(/\s+/g, ' ').trim();
        return txt.slice(0, 80);
    }

    function walk(root, frameOffsetX, frameOffsetY, framePath) {
        if (!root || counter >= MAX_REFS) return;
        const nodes = root.querySelectorAll ? root.querySelectorAll('*') : [];
        for (const el of nodes) {
            if (counter >= MAX_REFS) break;
            if (el.id === '__nola_som_overlay') continue;
            if (isInteractive(el)) {
                const r = el.getBoundingClientRect();
                const onscreen = r.bottom + frameOffsetY > 0 && r.top + frameOffsetY < innerHeight &&
                    r.right + frameOffsetX > 0 && r.left + frameOffsetX < innerWidth;
                if (onscreen === viewportPass && isVisible(el, r)) {
                    counter += 1;
                    if (!ids.has(el)) ids.set(el, 'e' + nextRef++);
                    const ref = ids.get(el);
                    refs[ref] = { el, frameOffsetX, frameOffsetY };
                    const tag = el.tagName.toLowerCase();
                    const item = {
                        ref,
                        tag,
                        role: el.getAttribute('role') || (tag === 'a' ? 'link' : tag === 'button' ? 'button' : tag),
                        name: labelFor(el),
                        x: Math.round(frameOffsetX + r.left + r.width / 2),
                        y: Math.round(frameOffsetY + r.top + r.height / 2),
                        width: Math.round(r.width),
                        height: Math.round(r.height)
                    };
                    if (el.id) item.id = el.id.slice(0, 96);
                    if (tag === 'a') {
                        const href = el.getAttribute('href');
                        if (href && !href.startsWith('javascript:')) item.href = href.slice(0, 160);
                    }
                    if (tag === 'input' || tag === 'textarea' || tag === 'select') {
                        item.type = el.type || tag;
                        if (typeof el.value === 'string' && el.type !== 'password') {
                            item.value = el.value.slice(0, 80);
                        }
                        if (el.type === 'checkbox' || el.type === 'radio') item.checked = !!el.checked;
                    }
                    if (el.isContentEditable) item.contentEditable = true;
                    if (el.disabled || el.getAttribute('aria-disabled') === 'true') item.disabled = true;
                    if (framePath) item.frame = framePath.slice(0, 96);
                    if (!item.name) delete item.name;
                    if (!item.value) delete item.value;
                    if (item.role === tag) delete item.role;
                    const bytes = encoder.encode(JSON.stringify(item)).length + 1;
                    if (bytes > available) {
                        delete refs[ref];
                        truncated = true;
                        counter = MAX_REFS;
                        break;
                    }
                    available -= bytes;
                    elements.push(item);
                }
            }
            if (el.shadowRoot) {
                walk(el.shadowRoot, frameOffsetX, frameOffsetY, framePath);
            }
            if (el.tagName === 'IFRAME') {
                try {
                    const doc = el.contentDocument;
                    if (doc) {
                        const fr = el.getBoundingClientRect();
                        walk(doc, frameOffsetX + fr.left + el.clientLeft, frameOffsetY + fr.top + el.clientTop, (framePath ? framePath + '>' : '') + (el.id || el.name || 'iframe'));
                    }
                } catch (_) {}
            }
        }
    }

    walk(document, 0, 0, '');
    // A long navigation menu must not crowd out controls after scrolling.
    viewportPass = false;
    walk(document, 0, 0, '');
    window.__nolaRefs = refs;
    const text = collectPageState(0);
    let excerpt = text;
    while (encoder.encode(JSON.stringify(excerpt)).length > 6800)
        excerpt = excerpt.slice(0, Math.floor(excerpt.length * 0.85));
    const vw = window.innerWidth || 0;
    const vh = window.innerHeight || 0;
    return {
        url: location.href.slice(0, 360),
        title: document.title.slice(0, 120),
        viewport: { width: vw, height: vh, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) },
        text: excerpt,
        truncated: truncated || counter >= MAX_REFS || excerpt.length < text.length || text.length >= 4000,
        element_count: elements.length,
        elements
    };
})()"#
);

const FRAME_OFFSET_JS: &str = r#"function liveFrameOffset(el, fallbackX, fallbackY) {
    let ox = 0, oy = 0, walked = false;
    try {
        let win = el.ownerDocument?.defaultView;
        while (win && win !== window) {
            const fe = win.frameElement;
            if (!fe) break;
            const fr = fe.getBoundingClientRect();
            ox += fr.left + fe.clientLeft; oy += fr.top + fe.clientTop; walked = true; win = win.parent;
        }
    } catch (_) {}
    return walked ? { ox, oy } : { ox: fallbackX || 0, oy: fallbackY || 0 };
}"#;

/// Draws Set-of-Mark numbered bounding boxes (`e1`, `e2`, ...) for `window.__nolaRefs`.
fn som_show_overlay_js() -> String {
    format!(
        r#"(() => {{
    const old = document.getElementById('__nola_som_overlay');
    if (old) old.remove();
    const refs = window.__nolaRefs || {{}};
    const host = document.createElement('div');
    host.id = '__nola_som_overlay';
    host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';
    {FRAME_OFFSET_JS}
    let count = 0;
    for (const [ref, entry] of Object.entries(refs)) {{
        const el = entry && entry.el ? entry.el : entry;
        if (!el || !el.isConnected || !el.getBoundingClientRect) continue;
        const r = el.getBoundingClientRect();
        const off = liveFrameOffset(el, entry?.frameOffsetX, entry?.frameOffsetY);
        const left = off.ox + r.left, top = off.oy + r.top;
        if (r.width < 2 || r.height < 2 || top + r.height < 0 || top > window.innerHeight || left + r.width < 0 || left > window.innerWidth) continue;
        const box = document.createElement('div');
        box.style.cssText = `position:fixed;left:${{left}}px;top:${{top}}px;width:${{r.width}}px;height:${{r.height}}px;border:2px solid #e11d48;border-radius:3px;box-sizing:border-box;`;
        const tag = document.createElement('span');
        tag.textContent = ref;
        tag.style.cssText = 'position:absolute;left:-2px;top:-16px;background:#e11d48;color:#fff;font:700 10px/14px monospace;padding:0 3px;border-radius:2px;';
        box.appendChild(tag);
        host.appendChild(box);
        count += 1;
    }}
    document.documentElement.appendChild(host);
    return count;
}})()"#
    )
}

const SOM_HIDE_OVERLAY_JS: &str = r#"(() => {
    const old = document.getElementById('__nola_som_overlay');
    if (old) old.remove();
    return true;
})()"#;

fn resolve_element_with_offset_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let ref_json = serde_json::to_string(&ref_id).unwrap_or_else(|_| "null".into());
    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".into());
    format!(
        r#"(() => {{
            const refId = {ref_json};
            const sel = {sel_json};
            {FRAME_OFFSET_JS}
            if (refId && window.__nolaRefs && window.__nolaRefs[refId]) {{
                const entry = window.__nolaRefs[refId];
                const el = entry && entry.el ? entry.el : entry;
                if (el && el.isConnected) {{
                    const off = liveFrameOffset(el, entry?.frameOffsetX, entry?.frameOffsetY);
                    return {{ el, ox: off.ox, oy: off.oy }};
                }}
            }}
            // A stale ref must not silently become a different selector match.
            if (refId) return null;
            if (sel) {{
                const direct = document.querySelector(sel);
                if (direct) return {{ el: direct, ox: 0, oy: 0 }};
                const stack = [{{ root: document, ox: 0, oy: 0 }}];
                while (stack.length) {{
                    const cur = stack.pop();
                    for (const node of cur.root.querySelectorAll('*')) {{
                        if (node.shadowRoot) {{
                            const found = node.shadowRoot.querySelector(sel);
                            if (found) return {{ el: found, ox: cur.ox, oy: cur.oy }};
                            stack.push({{ root: node.shadowRoot, ox: cur.ox, oy: cur.oy }});
                        }}
                        if (node.tagName === 'IFRAME') {{
                            try {{
                                const doc = node.contentDocument;
                                if (doc) {{
                                    const fr = node.getBoundingClientRect();
                                    const fx = cur.ox + fr.left, fy = cur.oy + fr.top;
                                    const found = doc.querySelector(sel);
                                    if (found) return {{ el: found, ox: fx, oy: fy }};
                                    stack.push({{ root: doc, ox: fx, oy: fy }});
                                }}
                            }} catch (_) {{}}
                        }}
                    }}
                }}
            }}
            return null;
        }})()"#
    )
}

fn resolve_element_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_with_offset_js(ref_id, selector);
    format!("(() => {{ const hit = {finder}; return hit ? hit.el : null; }})()")
}

fn resolve_center_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_with_offset_js(ref_id, selector);
    format!(
        r#"(() => {{
            const hit = {finder};
            if (!hit || !hit.el) return {{ ok: false, error: 'element not found (call snapshot first for fresh ref IDs or verify selector)' }};
            const e = hit.el;
            if (e.matches(':disabled, [aria-disabled="true"]')) return {{ ok: false, error: 'element disabled' }};
            e.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
            {FRAME_OFFSET_JS}
            const off = liveFrameOffset(e, hit.ox, hit.oy);
            const r = e.getBoundingClientRect();
            const win = e.ownerDocument.defaultView;
            const left = Math.max(0, r.left), right = Math.min(win.innerWidth, r.right);
            const top = Math.max(0, r.top), bottom = Math.min(win.innerHeight, r.bottom);
            if (right <= left || bottom <= top || win.getComputedStyle(e).opacity === '0')
                return {{ ok: false, error: 'element hidden or outside viewport' }};
            const x = (left + right) / 2, y = (top + bottom) / 2;
            let node = e, px = x, py = y;
            while (node) {{
                const root = node.getRootNode();
                const front = root.elementFromPoint(px, py);
                if (!front || (front !== node && !node.contains(front)))
                    return {{ ok: false, error: 'element covered; inspect the page before retrying' }};
                if (root.host) {{ node = root.host; continue; }}
                node = root.defaultView.frameElement;
                if (node) {{
                    const frame = node.getBoundingClientRect();
                    px += frame.left + node.clientLeft; py += frame.top + node.clientTop;
                }}
            }}
            return {{
                ok: true,
                x: px,
                y: py,
                left: off.ox + r.left,
                top: off.oy + r.top,
                scrollX: window.scrollX || 0,
                scrollY: window.scrollY || 0,
                width: r.width,
                height: r.height,
                tag: e.tagName.toLowerCase(),
                isContentEditable: !!e.isContentEditable
            }};
        }})()"#
    )
}

fn resolve_drag_centers_js(
    src_ref: Option<&str>,
    src_sel: Option<&str>,
    dst_ref: Option<&str>,
    dst_sel: Option<&str>,
) -> String {
    let src_finder = resolve_element_with_offset_js(src_ref, src_sel);
    let dst_finder = resolve_element_with_offset_js(dst_ref, dst_sel);
    format!(
        r#"(() => {{
            const srcHit = {src_finder};
            if (!srcHit || !srcHit.el) return {{ ok: false, error: 'drag source element not found (call snapshot first for fresh ref IDs or verify selector)' }};
            const dstHit = {dst_finder};
            if (!dstHit || !dstHit.el) return {{ ok: false, error: 'drag target element not found (call snapshot first for fresh ref IDs or verify selector)' }};
            const src = srcHit.el;
            const dst = dstHit.el;
            if (src.matches(':disabled, [aria-disabled="true"]')) return {{ ok: false, error: 'drag source element disabled' }};
            if (dst.matches(':disabled, [aria-disabled="true"]')) return {{ ok: false, error: 'drag target element disabled' }};
            {FRAME_OFFSET_JS}
            src.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
            const dstRect0 = dst.getBoundingClientRect();
            const dstWin = dst.ownerDocument.defaultView;
            const dstInView = dstRect0.width > 0 && dstRect0.height > 0 &&
                dstRect0.left >= 0 && dstRect0.top >= 0 &&
                dstRect0.right <= dstWin.innerWidth && dstRect0.bottom <= dstWin.innerHeight;
            if (!dstInView) {{
                dst.scrollIntoView({{ block: 'nearest', inline: 'nearest', behavior: 'instant' }});
            }}
            const pointFor = (el, hit, label) => {{
                const off = liveFrameOffset(el, hit.ox, hit.oy);
                const r = el.getBoundingClientRect();
                const win = el.ownerDocument.defaultView;
                const left = Math.max(0, r.left), right = Math.min(win.innerWidth, r.right);
                const top = Math.max(0, r.top), bottom = Math.min(win.innerHeight, r.bottom);
                if (right <= left || bottom <= top || win.getComputedStyle(el).opacity === '0') {{
                    return {{ ok: false, error: `${{label}} element hidden or outside viewport` }};
                }}
                return {{ ok: true, x: off.ox + (left + right) / 2, y: off.oy + (top + bottom) / 2 }};
            }};
            const p1 = pointFor(src, srcHit, 'drag source');
            if (!p1.ok) return p1;
            const p2 = pointFor(dst, dstHit, 'drag target');
            if (!p2.ok) return p2;
            return {{ ok: true, x1: p1.x, y1: p1.y, x2: p2.x, y2: p2.y }};
        }})()"#
    )
}

fn inspect_element_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_with_offset_js(ref_id, selector);
    format!(
        r#"(() => {{
            const hit = {finder};
            if (!hit || !hit.el) return {{ ok: false, error: 'element not found (call snapshot first for fresh ref IDs or verify selector)' }};
            const e = hit.el;
            const r = e.getBoundingClientRect();
            const win = e.ownerDocument?.defaultView || window;
            const cs = win.getComputedStyle(e);
            const attrs = {{}};
            for (const a of Array.from(e.attributes || [])) {{
                attrs[a.name] = String(a.value).slice(0, 500);
            }}
            const classes = Array.from(e.classList || []);
            const rawHtml = String(e.outerHTML || '');
            const truncated = rawHtml.length > 4096;
            const outer_html = truncated ? rawHtml.slice(0, 4096) : rawHtml;
            const tag = e.tagName.toLowerCase();
            let val = null;
            if ('value' in e && e.value !== undefined) {{
                val = (tag === 'input' && e.type === 'password') ? '[redacted]' : String(e.value).slice(0, 1000);
            }}
            return {{
                ok: true,
                tag,
                id: e.id || '',
                classes,
                attributes: attrs,
                rect: {{
                    x: Math.round((hit.ox + r.left) * 100) / 100,
                    y: Math.round((hit.oy + r.top) * 100) / 100,
                    left: Math.round((hit.ox + r.left) * 100) / 100,
                    top: Math.round((hit.oy + r.top) * 100) / 100,
                    right: Math.round((hit.ox + r.right) * 100) / 100,
                    bottom: Math.round((hit.oy + r.bottom) * 100) / 100,
                    width: Math.round(r.width * 100) / 100,
                    height: Math.round(r.height * 100) / 100
                }},
                computed_style: {{
                    display: cs?.display || '',
                    visibility: cs?.visibility || '',
                    opacity: cs?.opacity || '',
                    color: cs?.color || '',
                    backgroundColor: cs?.backgroundColor || '',
                    fontSize: cs?.fontSize || '',
                    width: cs?.width || '',
                    height: cs?.height || '',
                    position: cs?.position || '',
                    zIndex: cs?.zIndex || '',
                    overflow: cs?.overflow || '',
                    pointerEvents: cs?.pointerEvents || ''
                }},
                text: (e.innerText || e.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 2000),
                value: val,
                disabled: !!(e.disabled || e.getAttribute('aria-disabled') === 'true'),
                checked: ('checked' in e) ? !!e.checked : null,
                outer_html,
                outer_html_truncated: truncated
            }};
        }})()"#
    )
}

// ============================================================================
// ManagedBrowserSession & BrowserManager
// ============================================================================

struct ManagedBrowserSession {
    child: Option<Child>,
    cdp_port: u16,
    user_data_dir: PathBuf,
    persistent_profile: bool,
    active_target_id: Option<String>,
    cdp: Option<CdpSocket>,
}

impl ManagedBrowserSession {
    fn is_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(ch) => matches!(ch.try_wait(), Ok(None)),
            None => false,
        }
    }
}

fn terminate_browser_child(ch: &mut Child) {
    kill_process_group(ch, Duration::from_millis(250));
}

impl Drop for ManagedBrowserSession {
    fn drop(&mut self) {
        self.cdp = None;
        if let Some(mut ch) = self.child.take() {
            terminate_browser_child(&mut ch);
        }
        if !self.persistent_profile {
            let _ = fs::remove_dir_all(&self.user_data_dir);
        }
    }
}

/// Manages a local loopback Chromium CDP session plus the native extension bridge.
#[derive(Default)]
pub struct BrowserManager {
    session: Mutex<Option<ManagedBrowserSession>>,
    pub native_bridge: Arc<NativeBrowserBridge>,
}

impl BrowserManager {
    /// Construct a `BrowserManager` sharing an externally-owned `NativeBrowserBridge`
    /// (e.g. shared with `web_server.rs` so `target="attached"` routes to the live bridge).
    pub fn with_native_bridge(bridge: Arc<NativeBrowserBridge>) -> Self {
        Self {
            session: Mutex::new(None),
            native_bridge: bridge,
        }
    }

    pub fn native_bridge(&self) -> &Arc<NativeBrowserBridge> {
        &self.native_bridge
    }

    pub fn is_running(&self) -> bool {
        let mut g = self.session.lock().unwrap();
        if let Some(s) = g.as_mut() {
            if !s.is_alive() {
                *g = None;
                return false;
            }
            return true;
        }
        false
    }

    pub fn is_attached_connected(&self) -> bool {
        if self.native_bridge.is_locally_connected() {
            return true;
        }
        if let Some((base_url, token)) = remote_native_browser_config() {
            if let Ok(st) = query_remote_native_browser_status(&base_url, token.as_deref()) {
                return st.get("connected").and_then(Value::as_bool) == Some(true);
            }
        }
        false
    }

    pub fn status(&self) -> Value {
        let mut g = self.session.lock().unwrap();
        if let Some(s) = g.as_mut() {
            if !s.is_alive() {
                *g = None;
            }
        }
        let native_status = if self.native_bridge.is_locally_connected() {
            self.native_bridge.status()
        } else if let Some((base_url, token)) = remote_native_browser_config() {
            query_remote_native_browser_status(&base_url, token.as_deref())
                .unwrap_or_else(|_| self.native_bridge.status())
        } else {
            self.native_bridge.status()
        };
        match g.as_ref() {
            Some(s) => json!({
                "running": true,
                "cdp_endpoint": format!("http://127.0.0.1:{}", s.cdp_port),
                "active_target_id": s.active_target_id,
                "persistent_profile": s.persistent_profile,
                "cdp_connected": s.cdp.is_some(),
                "native_bridge": native_status
            }),
            None => json!({
                "running": false,
                "native_bridge": native_status
            }),
        }
    }

    fn start(&self, headless: bool, profile_name: Option<&str>) -> Result<Value, String> {
        let mut g = self.session.lock().unwrap();
        if let Some(s) = g.as_mut() {
            if s.is_alive() {
                return Ok(json!({
                    "running": true,
                    "cdp_endpoint": format!("http://127.0.0.1:{}", s.cdp_port),
                    "active_target_id": s.active_target_id,
                    "persistent_profile": s.persistent_profile
                }));
            }
            *g = None;
        }
        let bin = find_chromium_binary()
            .ok_or_else(|| "no Chrome/Chromium binary found on PATH".to_string())?;
        let port = allocate_loopback_port()?;
        let (profile_dir, persistent_profile) = if let Some(raw_name) = profile_name {
            let safe = sanitize_profile_name(raw_name)?;
            let base = std::env::var("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir())
                .join(".nola/browser-profiles")
                .join(safe);
            fs::create_dir_all(&base)
                .map_err(|e| format!("failed to create persistent browser profile dir: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
            }
            (base, true)
        } else {
            let tmp = std::env::temp_dir().join(format!("nola-v2-browser-{}-{}", port, new_id()));
            let _ = fs::create_dir_all(&tmp);
            (tmp, false)
        };

        let mut cmd = Command::new(&bin);
        scrub_sensitive_env(&mut cmd);
        cmd.arg(format!("--remote-debugging-port={port}"))
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--window-size=1280,900")
            .arg("--disable-gpu");
        if should_pass_no_sandbox() {
            cmd.arg("--no-sandbox");
        }
        // Chrome launched under Nola's isolated HOME cannot access the user's
        // login Keychain and would otherwise trigger a blocking Keychain dialog.
        #[cfg(target_os = "macos")]
        cmd.arg("--use-mock-keychain");
        #[cfg(target_os = "linux")]
        cmd.arg("--password-store=basic");
        if headless {
            cmd.arg("--headless=new");
        }
        cmd.arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_process_group(&mut cmd);

        let child = cmd.spawn().map_err(|e| {
            if !persistent_profile {
                let _ = fs::remove_dir_all(&profile_dir);
            }
            format!("failed to launch {bin}: {e}")
        })?;

        let client = loopback_http_client(2)?;
        let version_url = format!("http://127.0.0.1:{port}/json/version");
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut ready = false;
        while Instant::now() < deadline {
            if client
                .get(&version_url)
                .send()
                .map(|r| r.status().is_success())
                .unwrap_or(false)
            {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        if !ready {
            let mut ch = child;
            terminate_browser_child(&mut ch);
            if !persistent_profile {
                let _ = fs::remove_dir_all(&profile_dir);
            }
            return Err(format!(
                "browser launched ({bin}) but CDP port {port} did not become ready"
            ));
        }

        *g = Some(ManagedBrowserSession {
            child: Some(child),
            cdp_port: port,
            user_data_dir: profile_dir,
            persistent_profile,
            active_target_id: None,
            cdp: None,
        });
        Ok(json!({
            "running": true,
            "headless": headless,
            "binary": bin,
            "cdp_endpoint": format!("http://127.0.0.1:{port}"),
            "persistent_profile": persistent_profile
        }))
    }

    fn stop(&self) -> Value {
        let mut g = self.session.lock().unwrap();
        let was_running = g.take().is_some();
        json!({"stopped": was_running})
    }

    fn cdp_port(&self) -> Result<u16, String> {
        let mut g = self.session.lock().unwrap();
        if let Some(s) = g.as_mut() {
            if !s.is_alive() {
                *g = None;
            }
        }
        g.as_ref()
            .map(|s| s.cdp_port)
            .ok_or_else(|| "browser is not running; call browser with action='start' first".into())
    }

    fn active_target_id(&self) -> Option<String> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.active_target_id.clone())
    }

    fn set_active_target_id(&self, target_id: Option<String>) {
        if let Some(s) = self.session.lock().unwrap().as_mut() {
            if s.active_target_id != target_id {
                s.cdp = None; // Drop old tab socket so next call attaches cleanly to the new tab
            }
            s.active_target_id = target_id;
        }
    }

    fn list_tabs(&self) -> Result<Vec<Value>, String> {
        let port = self.cdp_port()?;
        let client = loopback_http_client(5)?;
        let resp = client
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .map_err(|e| format!("cdp list failed: {e}"))?;
        let tabs: Vec<Value> = resp.json().map_err(|e| e.to_string())?;
        Ok(tabs
            .into_iter()
            .filter(|t| t.get("type").and_then(Value::as_str) == Some("page"))
            .collect())
    }

    fn switch_page(&self, args: &Value) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        if tabs.is_empty() {
            return Err("no active browser page targets".into());
        }
        let target_id_arg = args.get("target_id").and_then(Value::as_str);
        let index_arg = args
            .get("tab_index")
            .or_else(|| args.get("index"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let url_sub = trimmed_str_any(args, &["url_substring", "url"]);

        let found = if let Some(tid) = target_id_arg {
            tabs.iter().enumerate().find(|(_, t)| t.get("id").and_then(Value::as_str) == Some(tid))
        } else if let Some(idx) = index_arg {
            tabs.get(idx).map(|t| (idx, t))
        } else if let Some(sub) = url_sub {
            let sub_lc = sub.to_ascii_lowercase();
            let mut matches = tabs.iter().enumerate().filter(|(_, t)| {
                str_or(t, "url", "").to_ascii_lowercase().contains(&sub_lc)
                    || str_or(t, "title", "").to_ascii_lowercase().contains(&sub_lc)
            });
            let first = matches.next();
            if matches.next().is_some() {
                return Err("multiple pages matched; select a target_id from tabs".into());
            }
            first
        } else {
            return Err(
                "switch_page requires 'tab_index' (or 'index'), 'url_substring' (or 'url'), or 'target_id'"
                    .into(),
            );
        };

        let Some((idx, tab)) = found else {
            return Err(format!("no matching browser page found among {} open tab(s)", tabs.len()));
        };
        let tid = tab
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "selected tab missing id".to_string())?
            .to_string();
        let port = self.cdp_port()?;
        let client = loopback_http_client(3)?;
        let _ = client.get(format!("http://127.0.0.1:{port}/json/activate/{tid}")).send();
        self.set_active_target_id(Some(tid.clone()));
        Ok(json!({
            "ok": true,
            "index": idx,
            "target_id": tid,
            "url": str_or(tab, "url", ""),
            "title": str_or(tab, "title", "")
        }))
    }

    fn resolve_active_ws_url(&self) -> Result<String, String> {
        let tabs = self.list_tabs()?;
        if tabs.is_empty() {
            return Err("no active browser page target".into());
        }
        let active_id = self.active_target_id();
        let chosen = active_id
            .as_deref()
            .and_then(|tid| tabs.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(tid)))
            .or_else(|| if active_id.is_none() { tabs.first() } else { None })
            .ok_or_else(|| "selected tab closed; list tabs and switch_page before continuing".to_string())?;

        if let Some(tid) = chosen.get("id").and_then(Value::as_str) {
            self.set_active_target_id(Some(tid.to_string()));
        }
        chosen
            .get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| "selected browser tab missing webSocketDebuggerUrl".to_string())
    }

    fn with_connected_session<T>(
        &self,
        ws_url: &str,
        f: impl FnOnce(&mut ManagedBrowserSession) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut g = self.session.lock().unwrap();
        let session = g
            .as_mut()
            .ok_or_else(|| "browser is not running; call browser with action='start' first".to_string())?;
        if session.cdp.as_ref().is_none_or(|c| c.ws_url != ws_url) {
            session.cdp = Some(CdpSocket::connect(ws_url)?);
        }
        f(session)
    }

    fn browser_ws_url(&self) -> Result<String, String> {
        let port = self.cdp_port()?;
        let client = loopback_http_client(3)?;
        let resp = client
            .get(format!("http://127.0.0.1:{port}/json/version"))
            .send()
            .map_err(|e| format!("cdp version failed: {e}"))?;
        let body: Value = resp.json().map_err(|e| e.to_string())?;
        body.get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| "browser /json/version missing webSocketDebuggerUrl".to_string())
    }

    fn resolve_any_page_ws_url(&self) -> Result<String, String> {
        self.resolve_active_ws_url().or_else(|_| {
            let tabs = self.list_tabs()?;
            let first = tabs
                .first()
                .ok_or_else(|| "no active browser page target".to_string())?;
            if let Some(tid) = first.get("id").and_then(Value::as_str) {
                self.set_active_target_id(Some(tid.to_string()));
            }
            first
                .get("webSocketDebuggerUrl")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .ok_or_else(|| "fallback browser tab missing webSocketDebuggerUrl".to_string())
        })
    }

    fn new_tab(&self, url: &str, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let new_tid = if let Ok(browser_ws) = self.browser_ws_url() {
            let mut sock = CdpSocket::connect_raw(&browser_ws)?;
            let res = sock.cdp("Target.createTarget", json!({ "url": url }), cancel)?;
            let tid = res
                .get("targetId")
                .and_then(Value::as_str)
                .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
                .to_string();
            let _ = sock.send_cmd(
                "Target.activateTarget",
                json!({ "targetId": tid }),
                cancel,
                Duration::from_secs(3),
            );
            tid
        } else {
            let ws_url = self.resolve_any_page_ws_url()?;
            self.with_connected_session(&ws_url, |session| {
                let res = session
                    .cdp
                    .as_mut()
                    .unwrap()
                    .cdp("Target.createTarget", json!({ "url": url }), cancel);
                let res = match res {
                    Ok(v) => v,
                    Err(e) => {
                        session.cdp = None;
                        return Err(e);
                    }
                };
                let tid = res
                    .get("targetId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
                    .to_string();
                let _ = session.cdp.as_mut().unwrap().send_cmd(
                    "Target.activateTarget",
                    json!({ "targetId": tid }),
                    cancel,
                    Duration::from_secs(3),
                );
                Ok(tid)
            })?
        };
        self.set_active_target_id(Some(new_tid.clone()));
        Ok(json!({ "ok": true, "target_id": new_tid, "url": url }))
    }

    fn close_tab(&self, target_id: Option<&str>, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        let active = self.active_target_id();
        let active_exists = active
            .as_deref()
            .is_some_and(|aid| tabs.iter().any(|t| t.get("id").and_then(Value::as_str) == Some(aid)));
        let tid = target_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| if active_exists { active.clone() } else { None })
            .or_else(|| tabs.first().and_then(|t| t.get("id").and_then(Value::as_str)).map(ToString::to_string))
            .ok_or_else(|| "no active browser tab to close".to_string())?;

        if let Ok(browser_ws) = self.browser_ws_url() {
            let mut sock = CdpSocket::connect_raw(&browser_ws)?;
            let res = sock.cdp("Target.closeTarget", json!({ "targetId": tid }), cancel)?;
            if res.get("success") == Some(&Value::Bool(false)) {
                return Err(format!("failed to close browser tab '{tid}'"));
            }
            if let Some(session) = self.session.lock().unwrap().as_mut() {
                if session.active_target_id.as_deref() == Some(tid.as_str()) || !active_exists {
                    session.active_target_id = None;
                    session.cdp = None;
                }
            }
        } else {
            let ws_url = self.resolve_any_page_ws_url()?;
            self.with_connected_session(&ws_url, |session| {
                let closing_active = session.active_target_id.as_deref() == Some(tid.as_str());
                let res = session
                    .cdp
                    .as_mut()
                    .unwrap()
                    .cdp("Target.closeTarget", json!({ "targetId": tid }), cancel);
                match res {
                    Ok(v) => {
                        if v.get("success") == Some(&Value::Bool(false)) {
                            return Err(format!("failed to close browser tab '{tid}'"));
                        }
                    }
                    Err(e)
                        if closing_active
                            && (e.contains("closed by peer")
                                || e.contains("closed by remote")
                                || e.contains("Broken pipe")) =>
                    {
                        // Closing the tab that owns the current CDP WebSocket terminates the socket.
                    }
                    Err(e) => {
                        session.cdp = None;
                        return Err(e);
                    }
                }
                if closing_active || !active_exists {
                    session.active_target_id = None;
                    session.cdp = None;
                }
                Ok(())
            })?;
        }
        if self.active_target_id().is_none() {
            let next_active = self.list_tabs().ok().and_then(|remaining| {
                remaining
                    .into_iter()
                    .find_map(|t| t.get("id").and_then(Value::as_str).map(ToString::to_string))
            });
            self.set_active_target_id(next_active);
        }
        Ok(json!({
            "ok": true,
            "closed_target_id": tid,
            "active_target_id": self.active_target_id()
        }))
    }

    /// Run a CDP action over the persistent native Rust WebSocket connection.
    /// Any `CdpSocket` error clears `session.cdp` so a failed/timed-out/cancelled/desynced
    /// call never bricks the managed session. Only read-only inspection actions auto-retry
    /// once on WebSocket drop.
    fn execute_cdp_action(
        &self,
        op: &str,
        params: &Value,
        workspace_root: &Path,
        screenshot_out: Option<&Path>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let ws_url = self.resolve_active_ws_url()?;
        self.with_connected_session(&ws_url, |session| {
            let res = run_cdp_op(session.cdp.as_mut().unwrap(), op, params, workspace_root, screenshot_out, cancel);
            match res {
                Ok(v) => Ok(v),
                Err(first_err) => {
                    session.cdp = None;
                    let is_drop = !first_err.contains("cancelled")
                        && (first_err.contains("ws ")
                            || first_err.contains("closed")
                            || first_err.contains("Broken pipe"));
                    if is_drop && is_idempotent_read_cdp_op(op) {
                        session.cdp = Some(CdpSocket::connect(&ws_url)?);
                        let retry_res = run_cdp_op(
                            session.cdp.as_mut().unwrap(),
                            op,
                            params,
                            workspace_root,
                            screenshot_out,
                            cancel,
                        );
                        if retry_res.is_err() {
                            session.cdp = None;
                        }
                        retry_res
                    } else {
                        Err(first_err)
                    }
                }
            }
        })
    }
}

fn is_idempotent_read_cdp_op(op: &str) -> bool {
    matches!(
        op,
        "status"
            | "snapshot"
            | "screenshot"
            | "console_logs"
            | "network_events"
            | "network_body"
            | "inspect_element"
            | "storage"
            | "tabs"
            | "accessibility_snapshot"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KeySpec {
    key: String,
    code: String,
    vk: i64,
    text: Option<String>,
    modifiers: i64,
}

fn modifier_bit(name: &str) -> Option<i64> {
    match name.trim().to_ascii_lowercase().as_str() {
        "alt" | "option" => Some(1),
        "ctrl" | "control" => Some(2),
        "meta" | "cmd" | "command" | "super" => Some(4),
        "shift" => Some(8),
        _ => None,
    }
}

fn resolve_key_spec(raw_key: &str, modifiers_arg: Option<&Value>) -> Result<KeySpec, String> {
    let trimmed = raw_key.trim();
    if trimmed.is_empty() && raw_key != " " {
        return Err("browser press_key requires non-empty 'key'".into());
    }

    let mut modifiers: i64 = 0;
    if let Some(arr) = modifiers_arg.and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(m) = item.as_str().and_then(modifier_bit) {
                modifiers |= m;
            }
        }
    } else if let Some(s) = modifiers_arg.and_then(|v| v.as_str()) {
        for part in s.split(['+', ',', ' ']) {
            if let Some(m) = modifier_bit(part) {
                modifiers |= m;
            }
        }
    }

    // Parse chord syntax such as "Cmd+a" or "Ctrl+Shift+K"
    let base_key = if raw_key != "+" && trimmed.contains('+') {
        let parts: Vec<&str> = trimmed.split('+').collect();
        let mut last_key = "";
        for (i, part) in parts.iter().enumerate() {
            if i + 1 < parts.len() {
                if let Some(bit) = modifier_bit(part) {
                    modifiers |= bit;
                    continue;
                }
            }
            last_key = part.trim();
        }
        if last_key.is_empty() {
            trimmed
        } else {
            last_key
        }
    } else if raw_key == " " {
        "Space"
    } else {
        trimmed
    };

    let has_cmd_or_ctrl = (modifiers & (2 | 4)) != 0;
    let (key, code, vk, text) = match base_key.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("Enter".into(), "Enter".into(), 13, Some("\r".into())),
        "tab" => ("Tab".into(), "Tab".into(), 9, None),
        "backspace" => ("Backspace".into(), "Backspace".into(), 8, None),
        "escape" | "esc" => ("Escape".into(), "Escape".into(), 27, None),
        "delete" | "del" => ("Delete".into(), "Delete".into(), 46, None),
        "space" | "spacebar" => (
            " ".into(),
            "Space".into(),
            32,
            if has_cmd_or_ctrl { None } else { Some(" ".into()) },
        ),
        "arrowup" | "up" => ("ArrowUp".into(), "ArrowUp".into(), 38, None),
        "arrowdown" | "down" => ("ArrowDown".into(), "ArrowDown".into(), 40, None),
        "arrowleft" | "left" => ("ArrowLeft".into(), "ArrowLeft".into(), 37, None),
        "arrowright" | "right" => ("ArrowRight".into(), "ArrowRight".into(), 39, None),
        "home" => ("Home".into(), "Home".into(), 36, None),
        "end" => ("End".into(), "End".into(), 35, None),
        "pageup" => ("PageUp".into(), "PageUp".into(), 33, None),
        "pagedown" => ("PageDown".into(), "PageDown".into(), 34, None),
        _ => {
            let mut chars = base_key.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let (code, vk) = if ch.is_ascii_alphabetic() {
                    let upper = ch.to_ascii_uppercase();
                    (format!("Key{upper}"), upper as i64)
                } else if ch.is_ascii_digit() {
                    (format!("Digit{ch}"), ch as i64)
                } else {
                    (String::new(), 0)
                };
                let key_str = ch.to_string();
                let txt = if has_cmd_or_ctrl {
                    None
                } else {
                    Some(key_str.clone())
                };
                (key_str, code, vk, txt)
            } else {
                (base_key.to_string(), base_key.to_string(), 0, None)
            }
        }
    };

    Ok(KeySpec {
        key,
        code,
        vk,
        text,
        modifiers,
    })
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> (&str, bool) {
    if s.len() <= max_bytes {
        return (s, false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
}

fn run_cdp_op(
    sock: &mut CdpSocket,
    op: &str,
    params: &Value,
    workspace_root: &Path,
    screenshot_out: Option<&Path>,
    cancel: Option<&AtomicBool>,
) -> Result<Value, String> {
    let ref_id = trimmed_str_any(params, &["ref", "ref_id"]);
    let selector = trimmed_str(params, "selector");

    match op {
        "navigate" => {
            let url = params
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "browser navigate requires 'url'".to_string())?;
            let wait_until = str_or(params, "wait_until", "load");
            let timeout_ms = u64_or(params, "timeout_ms", 10_000).clamp(200, 30_000);
            let prev_url = sock.eval_str("location.href", cancel);
            // Clear stale page lifecycle events so we never mistake a previous load for this one
            sock.buffers.events.retain(|ev| {
                !matches!(
                    ev.get("method").and_then(Value::as_str),
                    Some("Page.loadEventFired" | "Page.domContentEventFired" | "Page.frameStoppedLoading")
                )
            });
            let nav = sock.cdp("Page.navigate", json!({ "url": url }), cancel)?;
            if let Some(err_text) = trimmed_str(&nav, "errorText") {
                return Err(format!("browser navigate failed ({url}): {err_text}"));
            }
            if wait_until != "none" && nav.get("loaderId").is_some() {
                let (target_event, target_state) = if wait_until == "domcontentloaded" {
                    ("Page.domContentEventFired", "interactive")
                } else {
                    ("Page.loadEventFired", "complete")
                };
                let started = Instant::now();
                let deadline = started + Duration::from_millis(timeout_ms);
                while Instant::now() < deadline {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err("browser navigate cancelled".into());
                    }
                    sock.drain_events(Duration::from_millis(60), cancel);
                    if sock.buffers.events.iter().any(|ev| {
                        let m = str_or(ev, "method", "");
                        m == target_event || (wait_until == "domcontentloaded" && m == "Page.loadEventFired")
                    }) {
                        break;
                    }
                    if started.elapsed() >= Duration::from_millis(150) {
                        let cur = sock.eval_str("location.href", cancel);
                        if (!cur.is_empty() && cur != prev_url) || started.elapsed() >= Duration::from_millis(500) {
                            let ready = sock.eval_str("document.readyState", cancel);
                            if ready == "complete" || (target_state == "interactive" && ready == "interactive") {
                                break;
                            }
                        }
                    }
                }
            }
            let _ = sock.send_cmd(
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
                cancel,
                Duration::from_secs(3),
            );
            let title = sock.eval_str("document.title", cancel);
            let cur_url = sock.eval_str("location.href", cancel);
            let current_url = if cur_url.is_empty() { url.to_string() } else { cur_url };
            Ok(json!({ "ok": true, "url": current_url, "title": title, "frameId": nav.get("frameId") }))
        }
        "go_back" | "go_forward" => {
            let is_back = op == "go_back";
            let hist = sock.cdp("Page.getNavigationHistory", json!({}), cancel)?;
            let idx = hist.get("currentIndex").and_then(Value::as_i64).unwrap_or(0);
            let target_idx = if is_back { idx - 1 } else { idx + 1 };
            let entry_id = (target_idx >= 0)
                .then(|| hist.get("entries").and_then(Value::as_array)?.get(target_idx as usize)?.get("id")?.as_i64())
                .flatten();
            if let Some(id) = entry_id {
                sock.cdp("Page.navigateToHistoryEntry", json!({"entryId": id}), cancel)?;
                Ok(json!({"ok": true, "direction": if is_back { "back" } else { "forward" }}))
            } else {
                Ok(json!({"ok": false, "error": if is_back { "no previous history entry" } else { "no forward history entry" }}))
            }
        }
        "reload" => {
            sock.cdp("Page.reload", json!({"ignoreCache": bool_or(params, "ignore_cache", false)}), cancel)?;
            Ok(json!({"ok": true, "reloaded": true}))
        }
        "handle_dialog" => {
            let accept = bool_or(params, "accept", true);
            let mut p = json!({ "accept": accept });
            if let Some(txt) = params.get("prompt_text").and_then(Value::as_str) {
                p["promptText"] = json!(txt);
            }
            sock.cdp("Page.handleJavaScriptDialog", p, cancel)?;
            Ok(json!({"ok": true, "accept": accept}))
        }
        "snapshot" => sock.eval_value(&snapshot_script(), cancel),
        "click" => {
            let button = str_or(params, "button", "left");
            let click_count = params
                .get("click_count")
                .or_else(|| params.get("clicks"))
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, 3);
            let coordinates = ref_id.is_none() && selector.is_none();
            let (x, y, meta_tag) = if let (true, Some(px), Some(py)) = (
                coordinates,
                params.get("x").and_then(Value::as_f64),
                params.get("y").and_then(Value::as_f64),
            ) {
                (px, py, "coordinate".to_string())
            } else {
                let info = match sock.resolve_center(ref_id, selector, cancel)? {
                    Ok(v) => v,
                    Err(not_found) => return Ok(not_found),
                };
                (
                    info["x"].as_f64().unwrap_or(0.0),
                    info["y"].as_f64().unwrap_or(0.0),
                    str_or(&info, "tag", "").to_string(),
                )
            };
            sock.dispatch_click(x, y, button, click_count, cancel)?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": meta_tag, "button": button, "click_count": click_count}))
        }
        "type_text" | "type" => {
            let text = str_or(params, "text", "");
            let clear = bool_or(params, "clear", false);
            let submit = bool_or(params, "submit", false);

            if ref_id.is_some() || selector.is_some() {
                let info = match sock.resolve_center(ref_id, selector, cancel)? {
                    Ok(v) => v,
                    Err(not_found) => return Ok(not_found),
                };
                sock.dispatch_click(info["x"].as_f64().unwrap_or(0.0), info["y"].as_f64().unwrap_or(0.0), "left", 1, cancel)?;
            }
            // Click handlers can redirect focus. Check before writing or submitting,
            // including when the caller asked to replace the currently focused field.
            let finder = resolve_element_js(ref_id, selector);
            let targeted = ref_id.is_some() || selector.is_some();
            let check = |select: bool| format!(r#"(() => {{
                let e = document.activeElement;
                while (e) {{
                    const nested = e.shadowRoot?.activeElement || e.contentDocument?.activeElement;
                    if (!nested) break;
                    e = nested;
                }}
                if (!e || ({targeted} && e !== {finder}) || e.disabled || e.readOnly) return false;
                const field = e.matches('textarea,input:not([type]),input:is([type=text],[type=email],[type=url],[type=tel],[type=search],[type=password],[type=number])');
                if (!field && !e.isContentEditable) return false;
                if ({select}) {{
                    if (field) e.select();
                    else {{
                        const r = e.ownerDocument.createRange();
                        r.selectNodeContents(e);
                        const s = e.ownerDocument.getSelection();
                        s.removeAllRanges(); s.addRange(r);
                    }}
                }}
                return true;
            }})()"#);
            if sock.eval_value(&check(clear), cancel)? != true {
                return Ok(json!({"ok":false,"error":"no matching focused editable field; take a fresh snapshot"}));
            }
            if !text.is_empty() {
                sock.cdp("Input.insertText", json!({ "text": text }), cancel)?;
            } else if clear {
                sock.dispatch_key(&resolve_key_spec("Backspace", None)?, cancel)?;
            }
            if submit {
                if sock.eval_value(&check(false), cancel)? != true {
                    return Ok(json!({"ok":false,"typed_len":text.chars().count(),"submitted":false,
                        "error":"focus changed after input; inspect the page before submitting"}));
                }
                sock.dispatch_key(&resolve_key_spec("Enter", None)?, cancel)?;
            }
            Ok(json!({"ok": true, "typed_len": text.chars().count(), "submitted": submit}))
        }
        "upload_file" => {
            let mut raw_paths: Vec<String> = Vec::new();
            if let Some(p) = trimmed_str(params, "path") {
                raw_paths.push(p.to_string());
            }
            if let Some(arr) = params.get("paths").and_then(Value::as_array) {
                raw_paths.extend(arr.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string));
            }
            if raw_paths.is_empty() {
                return Err("browser upload_file requires 'path' or 'paths'".into());
            }
            let mut verified_files = Vec::with_capacity(raw_paths.len());
            for raw in &raw_paths {
                let p = Path::new(raw);
                let candidate = if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) };
                let canonical = canonicalize_nearest_ancestor(&candidate);
                if !path_within_workspace(workspace_root, &canonical) {
                    return Err(format!("upload_file path '{}' escapes workspace boundary", raw));
                }
                let meta = fs::symlink_metadata(&canonical)
                    .map_err(|e| format!("upload_file cannot stat '{}': {e}", raw))?;
                if !meta.file_type().is_file() {
                    return Err(format!("upload_file target '{}' is not a regular file", raw));
                }
                verified_files.push(canonical.display().to_string());
            }
            let _ = sock.cdp("DOM.enable", json!({}), cancel);
            let _ = sock.cdp("DOM.getDocument", json!({"depth": 1}), cancel);
            let eval_res = sock.cdp("Runtime.evaluate", json!({ "expression": resolve_element_js(ref_id, selector), "returnByValue": false }), cancel)?;
            let Some(object_id) = eval_res.pointer("/result/objectId").and_then(Value::as_str) else {
                return Ok(json!({"ok": false, "error": "file input element not found"}));
            };
            sock.cdp("DOM.setFileInputFiles", json!({ "objectId": object_id, "files": verified_files }), cancel)?;
            Ok(json!({"ok": true, "files": verified_files}))
        }
        "eval" => {
            let expr = params.get("expression").or_else(|| params.get("script")).and_then(Value::as_str).unwrap_or("");
            Ok(json!({"ok": true, "value": sock.eval_value(expr, cancel)?}))
        }
        "scroll" => {
            let target = if ref_id.is_some() {
                resolve_element_js(ref_id, None)
            } else {
                "null".to_owned()
            };
            let args = json!({
                "ref": ref_id, "selector": selector,
                "x": params["x"], "y": params["y"],
                "delta_x": params["delta_x"], "delta_y": params["delta_y"],
                "direction": params["direction"], "amount": params["amount"],
            });
            let js = format!("({SCROLL_JS})({args},{target})");
            sock.eval_value(&js, cancel)
        }
        "press_key" => {
            let spec = resolve_key_spec(str_or(params, "key", ""), params.get("modifiers"))?;
            sock.dispatch_key(&spec, cancel)?;
            Ok(json!({
                "ok": true,
                "key": spec.key,
                "code": spec.code,
                "windowsVirtualKeyCode": spec.vk,
                "modifiers": spec.modifiers
            }))
        }
        "hover" => {
            let info = match sock.resolve_center(ref_id, selector, cancel)? {
                Ok(v) => v,
                Err(not_found) => return Ok(not_found),
            };
            let (x, y) = (info["x"].as_f64().unwrap_or(0.0), info["y"].as_f64().unwrap_or(0.0));
            sock.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y}), cancel)?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": info.get("tag")}))
        }
        "drag" => {
            let src_ref = params.get("source_ref").or_else(|| params.get("ref")).and_then(Value::as_str);
            let src_sel = params.get("source_selector").or_else(|| params.get("selector")).and_then(Value::as_str);
            let dst_ref = params.get("target_ref").and_then(Value::as_str);
            let dst_sel = params.get("target_selector").or_else(|| params.get("to_selector")).and_then(Value::as_str);
            let drag_info = sock.eval_value(
                &resolve_drag_centers_js(src_ref, src_sel, dst_ref, dst_sel),
                cancel,
            )?;
            if drag_info.get("ok") != Some(&Value::Bool(true)) {
                return Ok(drag_info);
            }
            let (x1, y1) = (
                drag_info["x1"].as_f64().unwrap_or(0.0),
                drag_info["y1"].as_f64().unwrap_or(0.0),
            );
            let (x2, y2) = (
                drag_info["x2"].as_f64().unwrap_or(0.0),
                drag_info["y2"].as_f64().unwrap_or(0.0),
            );
            sock.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x1, "y": y1, "buttons": 0}), cancel)?;
            sock.cdp("Input.dispatchMouseEvent", json!({"type": "mousePressed", "x": x1, "y": y1, "button": "left", "buttons": 1, "clickCount": 1}), cancel)?;
            for s in 1..=5 {
                let ix = x1 + (x2 - x1) * (s as f64) / 5.0;
                let iy = y1 + (y2 - y1) * (s as f64) / 5.0;
                sock.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": ix, "y": iy, "button": "left", "buttons": 1}), cancel)?;
            }
            sock.cdp("Input.dispatchMouseEvent", json!({"type": "mouseReleased", "x": x2, "y": y2, "button": "left", "buttons": 0, "clickCount": 1}), cancel)?;
            Ok(json!({"ok": true, "from": [x1, y1], "to": [x2, y2]}))
        }
        "select_option" => {
            let finder = resolve_element_js(ref_id, selector);
            let val_json = serde_json::to_string(&params.get("value").and_then(Value::as_str)).unwrap_or_else(|_| "null".into());
            let lbl_json = serde_json::to_string(
                &params
                    .get("option_label")
                    .or_else(|| params.get("label"))
                    .or_else(|| params.get("text"))
                    .and_then(Value::as_str),
            )
            .unwrap_or_else(|_| "null".into());
            let js = format!(
                r#"(() => {{
                    const e = {finder};
                    if (!e || e.tagName.toLowerCase() !== 'select') return {{ok:false, error:'select element not found'}};
                    const targetVal = {val_json};
                    const targetLbl = {lbl_json};
                    let matched = null;
                    for (const opt of Array.from(e.options)) {{
                        if ((targetVal !== null && opt.value === targetVal) || (targetLbl !== null && (opt.label || opt.text || '').trim() === targetLbl.trim())) {{
                            const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value');
                            if (desc && typeof desc.set === 'function') {{
                                desc.set.call(e, opt.value);
                            }} else {{
                                e.value = opt.value;
                            }}
                            opt.selected = true;
                            matched = {{value: opt.value, label: opt.text}};
                            break;
                        }}
                    }}
                    if (!matched) return {{ok:false, error:'matching option not found'}};
                    e.dispatchEvent(new Event('input', {{bubbles:true, composed:true}}));
                    e.dispatchEvent(new Event('change', {{bubbles:true, composed:true}}));
                    return {{ok:true, selected: matched}};
                }})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "set_checked" => {
            let finder = resolve_element_js(ref_id, selector);
            let checked = bool_or(params, "checked", true);
            let js = format!(
                r#"(() => {{
                    const e = {finder};
                    if (!e) return {{ok:false, error:'checkbox/radio/switch element not found'}};
                    const desired = {checked};
                    const tag = (e.tagName || '').toLowerCase();
                    const role = (e.getAttribute('role') || '').toLowerCase();
                    if (tag === 'input' && (e.type === 'checkbox' || e.type === 'radio')) {{
                        const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'checked');
                        if (desc && typeof desc.set === 'function') {{
                            desc.set.call(e, desired);
                        }} else {{
                            e.checked = desired;
                        }}
                        e.dispatchEvent(new Event('input', {{bubbles:true, composed:true}}));
                        e.dispatchEvent(new Event('change', {{bubbles:true, composed:true}}));
                        return {{ok:true, checked: !!e.checked}};
                    }}
                    if (role === 'switch' || role === 'checkbox' || role === 'radio' || e.hasAttribute('aria-checked')) {{
                        const current = e.getAttribute('aria-checked') === 'true';
                        if (current !== desired) {{
                            e.click();
                        }}
                        let after = e.getAttribute('aria-checked') === 'true';
                        if (after !== desired) {{
                            e.setAttribute('aria-checked', desired ? 'true' : 'false');
                            e.dispatchEvent(new Event('input', {{bubbles:true, composed:true}}));
                            e.dispatchEvent(new Event('change', {{bubbles:true, composed:true}}));
                            after = e.getAttribute('aria-checked') === 'true';
                        }}
                        return {{ok:true, checked: after}};
                    }}
                    return {{ok:false, error:'target element is not a checkbox, radio, or ARIA switch'}};
                }})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "wait_for" => {
            let sel = params.get("selector").and_then(Value::as_str);
            let txt = params.get("text").and_then(Value::as_str);
            let url_contains = trimmed_str(params, "url_contains");
            let hidden = bool_or(params, "hidden", false);
            let network_idle = bool_or(params, "network_idle", false);
            let timeout_ms = u64_or(params, "timeout_ms", 5000).clamp(100, 30_000);
            let sel_json = serde_json::to_string(&sel).unwrap_or_else(|_| "null".into());
            let txt_json = serde_json::to_string(&txt).unwrap_or_else(|_| "null".into());
            let url_json = serde_json::to_string(&url_contains).unwrap_or_else(|_| "null".into());
            let js = format!(
                r#"(() => {{
                    const sel = {sel_json};
                    const txt = {txt_json};
                    const urlSub = {url_json};
                    const wantHidden = {hidden};
                    let selOk = true;
                    if (sel) {{
                        const el = document.querySelector(sel);
                        if (wantHidden) {{
                            if (!el) {{ selOk = true; }}
                            else {{
                                const r = el.getBoundingClientRect();
                                const cs = window.getComputedStyle(el);
                                selOk = !cs || cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') === 0 || (r.width < 1 && r.height < 1);
                            }}
                        }} else {{ selOk = Boolean(el); }}
                    }}
                    const txtOk = txt ? ((document.body?.innerText || '').includes(txt)) : true;
                    const urlOk = urlSub ? (location.href.includes(urlSub)) : true;
                    return Boolean(selOk && txtOk && urlOk);
                }})()"#
            );
            let started = Instant::now();
            let deadline = started + Duration::from_millis(timeout_ms);
            let mut idle_since: Option<Instant> = None;
            let mut matched = false;
            while Instant::now() < deadline {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err("browser wait_for cancelled".into());
                }
                if network_idle {
                    sock.drain_events(Duration::from_millis(50), cancel);
                    if sock.buffers.in_flight_network_count() == 0 {
                        idle_since.get_or_insert_with(Instant::now);
                    } else {
                        idle_since = None;
                    }
                }
                let idle_ok = !network_idle || idle_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(500));
                if idle_ok && sock.eval_value(&js, cancel).ok() == Some(Value::Bool(true)) {
                    matched = true;
                    break;
                }
                if !network_idle {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Ok(json!({
                "ok": matched,
                "matched": matched,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "selector": sel,
                "text": txt,
                "url_contains": url_contains,
                "hidden": hidden,
                "network_idle": network_idle
            }))
        }
        "accessibility_snapshot" => {
            let _ = sock.cdp("Accessibility.enable", json!({}), cancel);
            let tree = sock.cdp("Accessibility.getFullAXTree", json!({"depth": 6}), cancel)?;
            let nodes: Vec<Value> = tree
                .get("nodes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .take(250)
                        .filter(|n| !bool_or(n, "ignored", false))
                        .filter_map(|n| {
                            let role = n.pointer("/role/value").and_then(Value::as_str).unwrap_or("");
                            let name = n.pointer("/name/value").and_then(Value::as_str).unwrap_or("");
                            (!role.is_empty() || !name.is_empty()).then(|| json!({
                                "nodeId": n.get("nodeId"),
                                "role": role,
                                "name": name.chars().take(120).collect::<String>(),
                                "value": n.pointer("/value/value")
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({"ok": true, "node_count": nodes.len(), "nodes": nodes}))
        }
        "console_logs" => {
            let dur_ms = u64_or(params, "duration_ms", 200).min(5000);
            if dur_ms > 0 {
                sock.drain_events(Duration::from_millis(dur_ms), cancel);
            }
            let level = params.get("level").and_then(Value::as_str);
            let filter = params.get("filter").or_else(|| params.get("text")).and_then(Value::as_str);
            let limit = u64_or(params, "limit", 100).clamp(1, MAX_CONSOLE_ENTRIES as u64) as usize;
            let clear = bool_or(params, "clear", false);
            let (logs, total_buffered) = sock.buffers.query_console(level, filter, limit, clear);
            let dialogs: Vec<Value> = sock.buffers.dialogs.iter().cloned().collect();
            Ok(json!({ "ok": true, "count": logs.len(), "total_buffered": total_buffered, "logs": logs, "dialogs": dialogs }))
        }
        "network_events" => {
            let dur_ms = u64_or(params, "duration_ms", 200).min(5000);
            let resources = sock
                .eval_value(
                    "performance.getEntriesByType('resource').slice(-100).map(e=>({name:e.name,initiatorType:e.initiatorType,duration_ms:Math.round(e.duration),transferSize:e.transferSize||0,responseStatus:e.responseStatus||null}))",
                    cancel,
                )
                .unwrap_or_else(|_| json!([]));
            if dur_ms > 0 {
                sock.drain_events(Duration::from_millis(dur_ms), cancel);
            }
            let failed_only = bool_or(params, "failed_only", false);
            let min_status = params.get("min_status").and_then(Value::as_u64).map(|s| s.min(u16::MAX as u64) as u16);
            let url_filter = params.get("filter").or_else(|| params.get("url_contains")).and_then(Value::as_str);
            let method_filter = params.get("method").and_then(Value::as_str);
            let resource_type_filter = params.get("resource_type").and_then(Value::as_str);
            let limit = u64_or(params, "limit", 100).clamp(1, MAX_NETWORK_ENTRIES as u64) as usize;
            let clear = bool_or(params, "clear", false);
            let (live, total_buffered) = sock.buffers.query_network(
                failed_only, min_status, url_filter, method_filter, resource_type_filter, limit, clear,
            );
            Ok(json!({
                "ok": true,
                "resource_count": resources.as_array().map(Vec::len).unwrap_or(0),
                "live_count": live.len(),
                "total_buffered": total_buffered,
                "resources": resources,
                "events": live
            }))
        }
        "network_body" => {
            let request_id = trimmed_str(params, "request_id")
                .ok_or_else(|| "browser network_body requires 'request_id'".to_string())?;
            let res = sock.cdp("Network.getResponseBody", json!({ "requestId": request_id }), cancel)?;
            let raw_body = str_or(&res, "body", "");
            let (body_slice, truncated) = truncate_utf8_bytes(raw_body, MAX_NETWORK_BODY_BYTES);
            Ok(json!({
                "ok": true,
                "request_id": request_id,
                "body": body_slice,
                "base64_encoded": bool_or(&res, "base64Encoded", false),
                "total_bytes": raw_body.len(),
                "truncated": truncated
            }))
        }
        "inspect_element" => {
            if ref_id.is_none() && selector.is_none() {
                return Err("browser inspect_element requires 'ref' or 'selector'".into());
            }
            sock.eval_value(&inspect_element_js(ref_id, selector), cancel)
        }
        "storage" => {
            let cookies_res = sock.cdp("Network.getCookies", json!({}), cancel).unwrap_or_else(|_| json!({ "cookies": [] }));
            let cookies: Vec<Value> = cookies_res
                .get("cookies")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter().take(200).map(|c| {
                        let val = str_or(c, "value", "");
                        let (preview, truncated) = truncate_utf8_bytes(val, 512);
                        json!({
                            "name": c.get("name"), "value": preview, "value_len": val.len(),
                            "value_truncated": truncated, "domain": c.get("domain"), "path": c.get("path"),
                            "httpOnly": c.get("httpOnly"), "secure": c.get("secure"),
                            "sameSite": c.get("sameSite"), "expires": c.get("expires")
                        })
                    }).collect()
                })
                .unwrap_or_default();
            let web_storage = sock
                .eval_value(
                    r#"(() => {
                        function readStore(s) {
                            const out = {};
                            try {
                                const len = Math.min(s.length, 100);
                                for (let i = 0; i < len; i++) {
                                    const k = s.key(i);
                                    if (k !== null) out[k] = String(s.getItem(k) || '').slice(0, 1024);
                                }
                            } catch (e) { return { __error: String(e) }; }
                            return out;
                        }
                        return { origin: location.origin || '', localStorage: readStore(window.localStorage), sessionStorage: readStore(window.sessionStorage) };
                    })()"#,
                    cancel,
                )
                .unwrap_or_else(|_| json!({"localStorage": {}, "sessionStorage": {}}));
            Ok(json!({
                "ok": true,
                "origin": web_storage.get("origin").cloned().unwrap_or_else(|| json!("")),
                "cookie_count": cookies.len(),
                "cookies": cookies,
                "localStorage": web_storage.get("localStorage").cloned().unwrap_or_else(|| json!({})),
                "sessionStorage": web_storage.get("sessionStorage").cloned().unwrap_or_else(|| json!({}))
            }))
        }
        "emulate" => {
            let mut applied = serde_json::Map::new();
            applied.insert("ok".into(), Value::Bool(true));
            if bool_or(params, "reset", false) {
                sock.cdp("Emulation.clearDeviceMetricsOverride", json!({}), cancel)?;
                let _ = sock.cdp("Emulation.setEmulatedMedia", json!({ "media": "", "features": [] }), cancel);
                applied.insert("reset".into(), Value::Bool(true));
                return Ok(Value::Object(applied));
            }
            let width = params.get("width").and_then(Value::as_i64);
            let height = params.get("height").and_then(Value::as_i64);
            let dsf = params.get("device_scale_factor").and_then(Value::as_f64).unwrap_or(1.0);
            let mobile = bool_or(params, "mobile", false);
            if width.is_some() || height.is_some() {
                let w = width.unwrap_or(1280).clamp(200, 7680);
                let h = height.unwrap_or(720).clamp(200, 4320);
                sock.cdp(
                    "Emulation.setDeviceMetricsOverride",
                    json!({ "width": w, "height": h, "deviceScaleFactor": dsf.clamp(0.5, 4.0), "mobile": mobile }),
                    cancel,
                )?;
                applied.insert("width".into(), json!(w));
                applied.insert("height".into(), json!(h));
                applied.insert("device_scale_factor".into(), json!(dsf));
                applied.insert("mobile".into(), json!(mobile));
            }
            if let Some(scheme) = trimmed_str(params, "color_scheme") {
                let norm = match scheme.to_ascii_lowercase().as_str() {
                    "dark" => "dark",
                    "light" => "light",
                    "no-preference" => "no-preference",
                    other => return Err(format!("unsupported color_scheme '{other}'; expected 'dark' or 'light'")),
                };
                sock.cdp("Emulation.setEmulatedMedia", json!({ "features": [{ "name": "prefers-color-scheme", "value": norm }] }), cancel)?;
                applied.insert("color_scheme".into(), json!(norm));
            }
            Ok(Value::Object(applied))
        }
        "screenshot" => {
            let annotate = bool_or(params, "annotate", false);
            let full_page = bool_or(params, "full_page", false);
            let mut annotated_count = 0u64;
            if annotate {
                let _ = sock.eval_value(&snapshot_script(), cancel);
                let overlay_js = som_show_overlay_js();
                annotated_count = sock.eval_value(&overlay_js, cancel).ok().and_then(|v| v.as_u64()).unwrap_or(0);
            }
            let mut cap_params = json!({ "format": "png" });
            if full_page {
                cap_params["captureBeyondViewport"] = json!(true);
                cap_params["fromSurface"] = json!(true);
            }
            let mut clipped = false;
            if ref_id.is_some() || selector.is_some() {
                let info = match sock.resolve_center(ref_id, selector, cancel)? {
                    Ok(v) => v,
                    Err(not_found) => {
                        if annotate {
                            let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel);
                        }
                        return Ok(not_found);
                    }
                };
                let scroll_x = info["scrollX"].as_f64().unwrap_or(0.0);
                let scroll_y = info["scrollY"].as_f64().unwrap_or(0.0);
                cap_params["clip"] = json!({
                    "x": (info["left"].as_f64().unwrap_or(0.0) + scroll_x).max(0.0),
                    "y": (info["top"].as_f64().unwrap_or(0.0) + scroll_y).max(0.0),
                    "width": info["width"].as_f64().unwrap_or(1.0).max(1.0),
                    "height": info["height"].as_f64().unwrap_or(1.0).max(1.0),
                    "scale": 1
                });
                clipped = true;
            }
            let cap_res = sock.cdp("Page.captureScreenshot", cap_params, cancel);
            if annotate {
                let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel);
            }
            let cap = cap_res?;
            let b64 = cap.get("data").and_then(Value::as_str).ok_or_else(|| "CDP Page.captureScreenshot returned no data".to_string())?;
            let raw = B64.decode(b64).map_err(|e| format!("invalid base64 screenshot from CDP: {e}"))?;
            let out_path = screenshot_out.ok_or_else(|| "missing screenshot output path".to_string())?;
            fs::write(out_path, &raw).map_err(|e| format!("failed to write browser screenshot: {e}"))?;
            Ok(json!({
                "ok": true, "bytes": raw.len(), "annotated": annotate,
                "annotated_refs": annotated_count, "full_page": full_page, "element_clipped": clipped
            }))
        }
        other => Err(format!("unsupported CDP op '{other}'")),
    }
}

fn is_blocked_metadata_ipv4(v4: std::net::Ipv4Addr) -> bool {
    v4.is_link_local() || v4.is_unspecified()
}

fn validate_browser_url(raw: &str, network_allowed: bool) -> Result<(), String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("browser navigate only allows http:// and https:// URLs".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL userinfo is not allowed in browser navigate".into());
    }
    match parsed.host() {
        Some(Host::Ipv4(v4)) => {
            if is_blocked_metadata_ipv4(v4) {
                return Err(format!(
                    "browser navigation to metadata/unspecified address '{v4}' is blocked"
                ));
            }
        }
        Some(Host::Ipv6(v6)) => {
            let is_link_local = (v6.segments()[0] & 0xffc0) == 0xfe80;
            let mapped_blocked = v6.to_ipv4_mapped().is_some_and(is_blocked_metadata_ipv4);
            if v6.is_unspecified() || is_link_local || mapped_blocked {
                return Err(format!(
                    "browser navigation to metadata/unspecified IPv6 address '{v6}' is blocked"
                ));
            }
        }
        Some(Host::Domain(d)) => {
            let lower = d.trim_end_matches('.').to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "metadata.google.internal" | "metadata.goog" | "instance-data" | "169.254.169.254"
            ) || lower.ends_with(".metadata.google.internal")
            {
                return Err(format!(
                    "browser navigation to cloud metadata host '{d}' is blocked"
                ));
            }
        }
        None => return Err("browser URL missing host".into()),
    }
    if !network_allowed {
        let is_loopback = match parsed.host() {
            Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(v4)) => v4.is_loopback(),
            Some(Host::Ipv6(v6)) => v6.is_loopback(),
            None => false,
        };
        if !is_loopback {
            return Err("browser navigation to non-loopback host blocked by network policy".into());
        }
    }
    Ok(())
}

fn find_chromium_binary() -> Option<String> {
    #[allow(unused_mut)]
    let mut candidates: Vec<String> = vec![
        "google-chrome".into(),
        "google-chrome-stable".into(),
        "chromium".into(),
        "chromium-browser".into(),
        "microsoft-edge".into(),
        "brave-browser".into(),
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(),
        "/Applications/Chromium.app/Contents/MacOS/Chromium".into(),
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser".into(),
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge".into(),
        "/Applications/Arc.app/Contents/MacOS/Arc".into(),
    ];

    #[cfg(target_os = "windows")]
    {
        candidates.push("chrome.exe".into());
        candidates.push("msedge.exe".into());
        for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                candidates.push(
                    root.join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe")
                        .display()
                        .to_string(),
                );
                candidates.push(
                    root.join("Microsoft")
                        .join("Edge")
                        .join("Application")
                        .join("msedge.exe")
                        .display()
                        .to_string(),
                );
            }
        }
        candidates.push(r"C:\Program Files\Google\Chrome\Application\chrome.exe".into());
        candidates.push(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe".into());
        candidates.push(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe".into());
        candidates.push(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".into());
    }

    let lookup_cmd = if cfg!(target_os = "windows") { "where" } else { "which" };
    for candidate in candidates {
        if Path::new(&candidate).is_file() {
            return Some(candidate);
        }
        if !candidate.contains('/') && !candidate.contains('\\')
            && Command::new(lookup_cmd)
                .arg(&candidate)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        {
            return Some(candidate);
        }
    }
    None
}

fn allocate_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())
}

const MANAGED_CDP_ACTIONS: &[&str] = &[
    "navigate", "go_back", "go_forward", "reload", "snapshot", "click", "type_text", "type",
    "eval", "scroll", "press_key", "hover", "drag", "select_option", "set_checked", "upload_file",
    "handle_dialog", "wait_for", "accessibility_snapshot", "console_logs", "network_events",
    "network_body", "inspect_element", "storage", "emulate",
];

const ATTACHED_EXTRA_ACTIONS: &[&str] = &["screenshot", "tabs", "new_tab", "close_tab", "switch_page"];

const ATTACHED_SUPPORTED_ACTIONS: &[&str] = &[
    "status", "tabs", "snapshot", "inspect_element", "navigate", "new_tab", "switch_page",
    "type", "storage", "click", "type_text", "scroll", "press_key", "hover", "drag",
    "select_option", "set_checked", "wait_for", "accessibility_snapshot", "console_logs",
    "network_events", "screenshot",
];

fn default_managed_headless(args: &Value) -> bool {
    if let Some(explicit) = args.get("headless").and_then(Value::as_bool) {
        return explicit;
    }
    if let Ok(v) = std::env::var("NOLA_BROWSER_HEADLESS") {
        let low = v.trim().to_ascii_lowercase();
        if matches!(low.as_str(), "1" | "true" | "yes") {
            return true;
        }
        if matches!(low.as_str(), "0" | "false" | "no") {
            return false;
        }
    }
    if std::env::var_os("CI").is_some() {
        return true;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        false
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none()
    }
}

fn cdp_payload_result(
    payload: Value,
    err_code: &str,
    default_err: &str,
    ok_summary: impl Into<String>,
) -> ToolExecutionResult {
    if payload.get("ok") == Some(&Value::Bool(false)) {
        let msg = payload.pointer("/error/message").and_then(Value::as_str).unwrap_or_else(|| str_or(&payload, "error", default_err)).to_string();
        ToolExecutionResult::err_structured(err_code, msg, Some(payload))
    } else {
        ToolExecutionResult::ok_structured(payload, ok_summary)
    }
}

pub struct BrowserTool;

impl ToolHandler for BrowserTool {
    fn spec(&self) -> ToolSpec {
        let mut all_actions: Vec<&str> = vec!["start", "status"];
        all_actions.extend_from_slice(MANAGED_CDP_ACTIONS);
        all_actions.extend_from_slice(ATTACHED_EXTRA_ACTIONS);
        all_actions.push("stop");
        let mut props = match json!({
            "action": { "type": "string", "enum": all_actions },
            "target": {
                "type": "string",
                "enum": ["managed", "attached"],
                "description": "Execution target. When omitted, auto-uses connected Chrome extension ('attached', with automatic 'Nola' Tab Group) if available and managed browser is not already running, otherwise auto-launches 'managed' Chromium CDP debugging browser. Both work in the background without window focus."
            },
            "url": { "type": "string" },
            "wait_until": { "type": "string", "enum": ["load", "domcontentloaded", "none"], "description": "Navigation readiness wait for action=navigate (default 'load')" },
            "profile": { "type": "string", "description": "Optional persistent profile for action=start. Omit or leave empty for a disposable session." },
            "ref": { "type": "string", "description": "Stable interactive element ref from snapshot (e.g. 'e1', 'e12') — preferred over CSS selector" },
            "selector": { "type": "string", "description": "Optional CSS selector fallback when 'ref' is not used" },
            "x": { "type": "number", "description": "Optional viewport X coordinate for click or scroll (use x and y together)" },
            "y": { "type": "number", "description": "Optional viewport Y coordinate for click or scroll (use x and y together)" },
            "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "Mouse button for action=click (default 'left')" },
            "click_count": { "type": "integer", "description": "Click count for action=click (1=single, 2=double)" },
            "text": { "type": "string", "description": "Text to type via real CDP Input.insertText or substring filter for wait_for/console_logs" },
            "clear": { "type": "boolean", "description": "Clear existing field content before typing, or clear buffered console_logs/network_events after reading (default false)" },
            "submit": { "type": "boolean", "description": "Press Enter after typing (default false)" },
            "annotate": { "type": "boolean", "description": "Overlay numbered Set-of-Mark ref boxes on screenshot (default false)" },
            "full_page": { "type": "boolean", "description": "Capture beyond viewport for action=screenshot (default false)" },
            "url_substring": { "type": "string", "description": "URL or title substring for action=switch_page" },
            "url_contains": { "type": "string", "description": "URL substring filter for wait_for or network_events" },
            "tab_index": { "type": "integer", "description": "0-based tab index for action=switch_page" },
            "target_id": { "type": "string", "description": "Explicit CDP target ID for action=switch_page or action=close_tab" },
            "source_ref": { "type": "string", "description": "Drag source ref ID for action=drag" },
            "target_ref": { "type": "string", "description": "Drag target ref ID for action=drag" },
            "source_selector": { "type": "string", "description": "Drag source CSS selector for action=drag" },
            "target_selector": { "type": "string", "description": "Drag target CSS selector for action=drag" }
        }) {
            Value::Object(m) => m,
            _ => unreachable!(),
        };
        if let Value::Object(extra) = json!({
            "value": { "type": "string", "description": "Option value for action=select_option" },
            "label": { "type": "string", "description": "Option label for action=select_option" },
            "checked": { "type": "boolean", "description": "Checked state for action=set_checked (default true)" },
            "path": { "type": "string", "description": "Workspace file path for action=upload_file" },
            "paths": { "type": "array", "items": { "type": "string" }, "description": "Workspace file paths for action=upload_file" },
            "accept": { "type": "boolean", "description": "Accept (true) or dismiss (false) JS alert/confirm/prompt for action=handle_dialog" },
            "prompt_text": { "type": "string", "description": "Optional text for JS prompt dialog in action=handle_dialog" },
            "expression": { "type": "string", "description": "JavaScript expression for action=eval" },
            "delta_y": { "type": "integer", "description": "Scroll pixels (+down, -up). Omit target for document; use x/y over a sidebar or selector inside a scrollable panel. Check moved, then snapshot for current viewport text." },
            "delta_x": { "type": "integer", "description": "Optional horizontal scroll delta in pixels for action=scroll" },
            "key": { "type": "string", "description": "Key name or chord for action=press_key (e.g. 'Enter', 'Escape', 'Tab', 'Cmd+a', 'Ctrl+Shift+K')" },
            "modifiers": { "type": "array", "items": { "type": "string" }, "description": "Optional modifier keys for action=press_key (e.g. ['Meta', 'Shift'])" },
            "level": { "type": "string", "enum": ["error", "warn", "log", "exception"], "description": "Filter console_logs by level" },
            "filter": { "type": "string", "description": "Substring filter for console_logs or network_events" },
            "limit": { "type": "integer", "description": "Max entries to return for console_logs or network_events" },
            "failed_only": { "type": "boolean", "description": "Return only failed or HTTP >= 400 requests for network_events" },
            "min_status": { "type": "integer", "description": "Filter network_events by minimum HTTP status code (e.g. 400)" },
            "method": { "type": "string", "description": "Filter network_events by HTTP method (e.g. 'POST')" },
            "resource_type": { "type": "string", "description": "Filter network_events by resource type (e.g. 'XHR', 'Fetch', 'Document')" },
            "request_id": { "type": "string", "description": "CDP request_id from network_events for action=network_body" },
            "hidden": { "type": "boolean", "description": "For action=wait_for, wait until selector is absent or hidden" },
            "network_idle": { "type": "boolean", "description": "For action=wait_for, wait until no in-flight network requests for 500ms" },
            "width": { "type": "integer", "description": "Viewport width in px for action=emulate" },
            "height": { "type": "integer", "description": "Viewport height in px for action=emulate" },
            "device_scale_factor": { "type": "number", "description": "Device pixel ratio for action=emulate (default 1)" },
            "mobile": { "type": "boolean", "description": "Emulate mobile viewport for action=emulate (default false)" },
            "color_scheme": { "type": "string", "enum": ["dark", "light", "no-preference"], "description": "Emulate prefers-color-scheme media feature for action=emulate" },
            "reset": { "type": "boolean", "description": "Clear emulation overrides for action=emulate" },
            "duration_ms": { "type": "integer", "description": "Capture duration in ms for console_logs/network_events (default 200)" },
            "timeout_ms": { "type": "integer", "description": "Wait timeout in ms for navigate, wait_for, or target=attached" },
            "headless": { "type": "boolean", "description": "Optional headless override for managed browser (defaults to false visible debugging window on macOS/Windows desktop, true in CI/headless Linux)" },
            "group": { "type": "boolean", "description": "For target=attached open_page/switch_page, place the tab in Chrome's 'Nola' Tab Group (default true)" },
            "group_title": { "type": "string", "description": "Optional Chrome Tab Group title for target=attached (default 'Nola')" },
            "group_color": { "type": "string", "enum": ["grey", "blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"], "description": "Optional Chrome Tab Group color for target=attached (default 'blue')" }
        }) {
            props.extend(extra);
        }
        ToolSpec {
            schema: ToolSchema {
                name: "browser".into(),
                description: "Primary tool for ALL web and browser tasks. Works out-of-the-box in the background without requiring window focus: you can call action='navigate' directly without calling 'start' first. Prefer read-only action='snapshot' (includes page text, interactive refs, and link hrefs without requiring approval) over 'eval' when reading page content. Supports two targets: (1) target='managed' auto-launches a dedicated Chromium CDP debugging browser (navigate -> snapshot assigning stable element refs 'e1', 'e2', ... across Shadow DOM & same-origin iframes -> click/type_text/hover/select_option/set_checked/upload_file using 'ref', CSS 'selector', or '(x, y)'); (2) target='attached' drives the user's logged-in Chrome via the Nola Native Browser Bridge extension and automatically organizes Nola tabs into a dedicated Chrome 'Nola' Tab Group (tabs -> switch_page with 0-based tab_index -> snapshot -> click/type_text using CSS selector or (x, y), never managed refs). When target is omitted, automatically uses 'attached' if connected (and managed is not running), otherwise 'managed'. Includes DevTools debugging actions: console_logs (with uncaught exceptions), network_events, network_body, inspect_element, storage, emulate, new_tab, close_tab, and screenshot (with annotate=true Set-of-Mark, full_page, or element clip).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": Value::Object(props),
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Browser,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action = str_or(&args, "action", "status");
        let target = if let Some(explicit) = args.get("target").and_then(Value::as_str) {
            explicit
        } else if matches!(action, "start" | "stop")
            || ctx.browser.is_running()
            || args.get("ref").is_some()
        {
            "managed"
        } else if ctx.browser.is_attached_connected() {
            if !ATTACHED_SUPPORTED_ACTIONS.contains(&action) {
                return ToolExecutionResult::err_structured(
                    "unsupported_action",
                    format!(
                        "action '{action}' is not supported on target='attached'; pass target='managed' if you want to use the managed debugging browser"
                    ),
                    None,
                );
            }
            "attached"
        } else {
            "managed"
        };

        if action == "navigate" {
            let Some(u) = args.get("url").and_then(Value::as_str) else {
                return ToolExecutionResult::err_structured("missing_param", "browser navigate requires 'url'", None);
            };
            if let Err(e) = validate_browser_url(u, ctx.network_allowed) {
                return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
            }
        } else if action == "new_tab" {
            if let Some(u) = trimmed_str(&args, "url").filter(|&s| s != "about:blank") {
                if let Err(e) = validate_browser_url(u, ctx.network_allowed) {
                    return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
                }
            }
        }

        if !matches!(target, "managed" | "attached") {
            return ToolExecutionResult::err_structured("invalid_param", "unknown browser target", None);
        }
        if target == "attached" {
            // Translate the public tool contract into the Native Messaging protocol.
            // Never fall through to managed Chrome or accept a model-supplied owner.
            let timeout_ms = u64_or(&args, "timeout_ms", 15_000).clamp(100, 30_000);
            let mut cmd = args.clone();
            let Some(obj) = cmd.as_object_mut() else {
                return ToolExecutionResult::err_structured("invalid_param", "expected browser arguments", None);
            };
            obj.remove("args");
            obj.insert("nola_owner_id".into(), json!(ctx.session_id));
            if obj.contains_key("ref") {
                return ToolExecutionResult::err_structured("invalid_param", "attached requires a selector from snapshot, not a managed ref", None);
            }
            let operation = match action {
                "status" => "status",
                "tabs" => "list_pages",
                "snapshot" => "inspect",
                "inspect_element" => "dom_snapshot",
                "navigate" | "new_tab" => {
                    if trimmed_str(&args, "url").is_none() {
                        return ToolExecutionResult::err_structured("missing_param", "attached navigation requires url", None);
                    }
                    obj.insert("new_tab".into(), json!(action == "new_tab"));
                    "open_page"
                }
                "switch_page" => {
                    if let Some(raw_tab_index) = args.get("tab_index") {
                        obj.remove("tab_index");
                        if let Some(index) = raw_tab_index.as_u64() {
                            obj.insert("index".into(), json!(index.saturating_add(1)));
                        } else {
                            return ToolExecutionResult::err_structured(
                                "invalid_param",
                                "switch_page tab_index must be a non-negative 0-based integer",
                                None,
                            );
                        }
                    } else if let Some(url) = trimmed_str(&args, "url_substring") {
                        obj.remove("url_substring");
                        obj.insert("url".into(), json!(url));
                    }
                    "switch_page"
                }
                "type" => "type_text",
                "storage" => "storage_state",
                "click" | "type_text" | "scroll" | "press_key" | "hover" | "drag"
                | "select_option" | "set_checked" | "wait_for" | "accessibility_snapshot"
                | "console_logs" | "network_events" | "screenshot" => action,
                _ => return ToolExecutionResult::err_structured(
                    "unsupported_action",
                    format!(
                        "attached Chrome browser does not support action '{action}'. Supported attached actions: navigate, snapshot, inspect_element, click, type_text, scroll, press_key, hover, drag, select_option, set_checked, wait_for, accessibility_snapshot, console_logs, network_events, screenshot, tabs, switch_page, new_tab, close_tab, go_back, go_forward, reload, storage, status. For JavaScript 'eval' or unsupported DevTools actions, use target=\"managed\"."
                    ),
                    None,
                ),
            };
            if operation == "type_text" {
                obj.insert("clear_first".into(), json!(bool_or(&args, "clear", false)));
                obj.insert("press_enter".into(), json!(bool_or(&args, "submit", false)));
            } else if operation == "select_option" {
                if trimmed_str(&args, "option_label").is_none() && trimmed_str(&args, "selector").is_some() {
                    if let Some(label) = trimmed_str(&args, "label") {
                        obj.insert("option_label".into(), json!(label));
                    }
                }
            } else if operation == "wait_for" {
                if args.get("hidden").and_then(Value::as_bool) == Some(true) && args.get("exists").is_none() {
                    obj.insert("exists".into(), json!(false));
                }
            } else if matches!(operation, "console_logs" | "network_events") {
                if let Some(level) = trimmed_str(&args, "level") {
                    let translated = match level.to_ascii_lowercase().as_str() {
                        "error" | "errors" | "exception" => "errors",
                        "warn" | "warning" | "warnings" => "warnings",
                        _ => "all",
                    };
                    obj.insert("level".into(), json!(translated));
                }
                if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
                    if !obj.contains_key("max_entries") {
                        obj.insert("max_entries".into(), json!(limit));
                    }
                }
            }
            obj.insert("action".into(), json!(operation));
            obj.insert("screenshot".into(), json!(action == "screenshot"));
            let bridge_result = if ctx.browser.native_bridge().is_locally_connected() {
                ctx.browser.native_bridge().queue_command_cancellable(
                    cmd,
                    Duration::from_millis(timeout_ms),
                    ctx.cancel.as_deref(),
                )
            } else if let Some((base_url, token)) = remote_native_browser_config() {
                if operation == "status" {
                    match query_remote_native_browser_status(&base_url, token.as_deref()) {
                        Ok(st) if st.get("connected").and_then(Value::as_bool) == Some(true) => Ok(st),
                        Ok(_) => Err(attached_bridge_unavailable_error(None)),
                        Err(e) => Err(attached_bridge_unavailable_error(Some(&e))),
                    }
                } else {
                    send_remote_native_browser_command(
                        &base_url,
                        token.as_deref(),
                        operation,
                        &cmd,
                        Duration::from_millis(timeout_ms),
                        ctx.cancel.as_deref(),
                    )
                }
            } else {
                Err(attached_bridge_unavailable_error(None))
            };
            return match bridge_result {
                Ok(v) => {
                    let mut payload = v.get("result").filter(|r| r.is_object()).unwrap_or(&v).clone();
                    // Older extensions include raw page markup and live password values.
                    // Keep element selectors, never forward those fields to the model.
                    if let Some(map) = payload.as_object_mut() {
                        map.remove("page_html");
                        map.remove("screenshot_data_url");
                    }
                    if let Some(elements) = payload["interactive_elements"].as_array_mut() {
                        for element in elements {
                            if str_or(element, "type", "").eq_ignore_ascii_case("password") {
                                element["text"] = json!("");
                            }
                        }
                    }
                    let mut res = cdp_payload_result(
                        payload.clone(),
                        "browser_action_failed",
                        "attached browser action failed",
                        format!("Attached browser {action} completed"),
                    );
                    if !res.is_error && action == "screenshot" {
                        let screenshot_err = payload
                            .get("screenshot_error")
                            .filter(|err| !err.is_null())
                            .map(|err| {
                                err.get("message")
                                    .and_then(Value::as_str)
                                    .or_else(|| err.as_str())
                                    .unwrap_or("attached browser screenshot failed")
                                    .to_string()
                            });
                        if let Some(err_msg) = screenshot_err {
                            res = ToolExecutionResult::err_structured(
                                "browser_screenshot_error",
                                err_msg,
                                Some(payload),
                            );
                        } else {
                            let raw_b64 = ["image_base64", "data", "screenshot_data_url"]
                                .iter()
                                .find_map(|k| v.get("result").and_then(|r| r.get(*k)).or_else(|| v.get(*k)).and_then(Value::as_str))
                                .map(|s| s.split_once(";base64,").map(|(_, b)| b).unwrap_or(s).trim())
                                .filter(|s| !s.is_empty());
                            match raw_b64.and_then(|b64| {
                                B64.decode(b64)
                                    .ok()
                                    .filter(|bytes| !bytes.is_empty())
                                    .map(|bytes| (b64, bytes))
                            }) {
                                Some((b64, bytes)) => {
                                    res = res.with_media(vec![png_attachment(
                                        "attached_browser_screenshot.png",
                                        &bytes,
                                        Some(b64),
                                    )]);
                                }
                                None => {
                                    res = ToolExecutionResult::err_structured(
                                        "browser_screenshot_error",
                                        "attached browser screenshot returned empty or invalid PNG data",
                                        Some(payload),
                                    );
                                }
                            }
                        }
                    }
                    res
                }
                Err(e) => ToolExecutionResult::err_structured("attached_browser_error", e, None),
            };
        }

        // Auto-start the managed CDP debugging browser on first navigation/interaction
        // so callers never hit a redundant "call action='start' first" failure.
        if !matches!(action, "status" | "start" | "stop" | "close_tab")
            && !ctx.browser.is_running()
        {
            let headless = default_managed_headless(&args);
            if let Err(e) = ctx.browser.start(headless, trimmed_str(&args, "profile")) {
                return ToolExecutionResult::err_structured("browser_start_error", e, None);
            }
        }

        match action {
            "status" => ToolExecutionResult::ok_structured(ctx.browser.status(), "Checked browser automation status"),
            "start" => match ctx.browser.start(default_managed_headless(&args), trimmed_str(&args, "profile")) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Started managed Chromium CDP session"),
                Err(e) => ToolExecutionResult::err_structured("browser_start_error", e, None),
            },
            "stop" => ToolExecutionResult::ok_structured(ctx.browser.stop(), "Stopped managed browser"),
            "tabs" => match ctx.browser.list_tabs() {
                Ok(tabs) => {
                    let count = tabs.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "active_target_id": ctx.browser.active_target_id(), "tabs": tabs}),
                        format!("Listed {count} browser tab(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("browser_error", e, None),
            },
            "new_tab" => match ctx.browser.new_tab(trimmed_str(&args, "url").unwrap_or("about:blank"), ctx.cancel.as_deref()) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Opened new browser tab"),
                Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
            },
            "close_tab" => match ctx.browser.close_tab(args.get("target_id").and_then(Value::as_str), ctx.cancel.as_deref()) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Closed browser tab"),
                Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
            },
            "switch_page" => match ctx.browser.switch_page(&args) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Switched active browser page"),
                Err(e) => ToolExecutionResult::err_structured("browser_switch_error", e, None),
            },
            a if MANAGED_CDP_ACTIONS.contains(&a) => {
                if action == "press_key" && args.get("key").and_then(Value::as_str).is_none_or(str::is_empty) {
                    return ToolExecutionResult::err_structured("missing_param", "browser press_key requires non-empty 'key'", None);
                }
                match ctx.browser.execute_cdp_action(action, &args, &ctx.workspace_root, None, ctx.cancel.as_deref()) {
                    Ok(v) => cdp_payload_result(v, "browser_action_failed", "browser action failed", format!("Browser {action} completed")),
                    Err(e) => ToolExecutionResult::err_structured("browser_action_error", e, None),
                }
            }
            "screenshot" => {
                let out_path = std::env::temp_dir().join(format!("nola-browser-shot-{}.png", new_id()));
                let res = match ctx.browser.execute_cdp_action(
                    "screenshot", &args, &ctx.workspace_root, Some(&out_path), ctx.cancel.as_deref(),
                ) {
                    Ok(v) => {
                        let out = cdp_payload_result(v, "browser_screenshot_error", "browser screenshot failed", "Captured browser screenshot");
                        if out.is_error {
                            out
                        } else {
                            let media = fs::read(&out_path)
                                .ok()
                                .map(|b| vec![png_attachment("browser_screenshot.png", &b, None)])
                                .unwrap_or_default();
                            out.with_media(media)
                        }
                    }
                    Err(e) => ToolExecutionResult::err_structured("browser_screenshot_error", e, None),
                };
                let _ = fs::remove_file(&out_path);
                res
            }
            other => ToolExecutionResult::err_structured("invalid_action", format!("unsupported browser action '{other}'"), None),
        }
    }
}
