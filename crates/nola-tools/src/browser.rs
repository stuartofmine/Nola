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
use std::sync::atomic::{AtomicBool, Ordering};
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

use crate::{canonicalize_nearest_ancestor, path_within_workspace, ToolContext, ToolHandler};

const MAX_BRIDGE_ITEMS: usize = 256;
const MAX_CDP_BUFFERED_EVENTS: usize = 256;
const MAX_CONSOLE_ENTRIES: usize = 256;
const MAX_NETWORK_ENTRIES: usize = 512;
const MAX_DIALOG_ENTRIES: usize = 16;
const MAX_NETWORK_BODY_BYTES: usize = 64 * 1024;
const DEFAULT_CDP_OP_TIMEOUT: Duration = Duration::from_secs(20);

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
        while q.len() >= MAX_BRIDGE_ITEMS {
            q.pop_front();
        }
        q.push_back(envelope);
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
        loop {
            if let Some(res) = self.take_result(&id) {
                return Ok(res);
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                let mut q = self.pending.lock().unwrap();
                q.retain(|item| {
                    item.get("command_id").and_then(|v| v.as_str()) != Some(id.as_str())
                });
                return Err(format!(
                    "attached browser bridge cancelled while waiting for command {id}"
                ));
            }
            if Instant::now() >= deadline {
                let mut q = self.pending.lock().unwrap();
                q.retain(|item| {
                    item.get("command_id").and_then(|v| v.as_str()) != Some(id.as_str())
                });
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
        while r.len() >= MAX_BRIDGE_ITEMS {
            r.pop_front();
        }
        r.push_back((command_id, result));
    }

    pub fn take_result(&self, command_id: &str) -> Option<Value> {
        let mut r = self.results.lock().unwrap();
        r.iter()
            .position(|(k, _)| k == command_id)
            .and_then(|pos| r.remove(pos))
            .map(|(_, v)| v)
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
    fn push_event(&mut self, ev: Value) {
        let method = ev.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let p = ev.get("params").unwrap_or(&Value::Null);
        match method {
            "Runtime.consoleAPICalled" => {
                let args_txt = p
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(format_cdp_remote_arg)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let (url, line, column, stack) = format_cdp_stack_frames(p.get("stackTrace"));
                let level = normalize_console_level(
                    p.get("type").and_then(|v| v.as_str()).unwrap_or("log"),
                );
                let entry = json!({
                    "source": "cdp_runtime",
                    "level": level,
                    "text": args_txt.chars().take(2000).collect::<String>(),
                    "url": url,
                    "line": line,
                    "column": column,
                    "stack": stack,
                    "timestamp": p.get("timestamp")
                });
                while self.console_entries.len() >= MAX_CONSOLE_ENTRIES {
                    self.console_entries.pop_front();
                }
                self.console_entries.push_back(entry);
            }
            "Log.entryAdded" => {
                if let Some(ent) = p.get("entry") {
                    let (stack_url, stack_line, stack_col, stack) =
                        format_cdp_stack_frames(ent.get("stackTrace"));
                    let url = ent
                        .get("url")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or(stack_url);
                    let line = ent.get("lineNumber").and_then(|v| v.as_i64()).or(stack_line);
                    let entry = json!({
                        "source": "cdp_log",
                        "level": normalize_console_level(ent.get("level").and_then(|v| v.as_str()).unwrap_or("info")),
                        "text": ent.get("text").and_then(|v| v.as_str()).unwrap_or("").chars().take(2000).collect::<String>(),
                        "url": url,
                        "line": line,
                        "column": stack_col,
                        "stack": stack,
                        "timestamp": ent.get("timestamp")
                    });
                    while self.console_entries.len() >= MAX_CONSOLE_ENTRIES {
                        self.console_entries.pop_front();
                    }
                    self.console_entries.push_back(entry);
                }
            }
            "Runtime.exceptionThrown" => {
                let details = p.get("exceptionDetails").unwrap_or(&Value::Null);
                let (stack_url, stack_line, stack_col, stack) =
                    format_cdp_stack_frames(details.get("stackTrace"));
                let text = details
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Uncaught exception");
                let description = details
                    .pointer("/exception/description")
                    .and_then(|v| v.as_str())
                    .or_else(|| details.pointer("/exception/value").and_then(|v| v.as_str()))
                    .unwrap_or(text);
                let url = details
                    .get("url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or(stack_url);
                let line = details
                    .get("lineNumber")
                    .and_then(|v| v.as_i64())
                    .or(stack_line);
                let column = details
                    .get("columnNumber")
                    .and_then(|v| v.as_i64())
                    .or(stack_col);
                let entry = json!({
                    "source": "cdp_exception",
                    "level": "exception",
                    "text": text.chars().take(1000).collect::<String>(),
                    "description": description.chars().take(2000).collect::<String>(),
                    "url": url,
                    "line": line,
                    "column": column,
                    "stack": stack,
                    "timestamp": p.get("timestamp")
                });
                while self.console_entries.len() >= MAX_CONSOLE_ENTRIES {
                    self.console_entries.pop_front();
                }
                self.console_entries.push_back(entry);
            }
            "Network.requestWillBeSent" => {
                let req_id = p
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let rq = p.get("request").unwrap_or(&Value::Null);
                let url = rq
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let method_str = rq
                    .get("method")
                    .and_then(|v| v.as_str())
                    .unwrap_or("GET")
                    .to_string();
                let resource_type = p
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Other")
                    .to_string();
                let started_ts = p.get("timestamp").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let req_headers = rq.get("headers").cloned().unwrap_or_else(|| json!({}));
                if !req_id.is_empty() {
                    if let Some(existing) = self
                        .network_entries
                        .iter_mut()
                        .rev()
                        .find(|r| r.request_id == req_id)
                    {
                        existing.url = url;
                        existing.method = method_str;
                        if !resource_type.is_empty() {
                            existing.resource_type = resource_type;
                        }
                        existing.request_headers = req_headers;
                        return;
                    }
                }
                while self.network_entries.len() >= MAX_NETWORK_ENTRIES {
                    self.network_entries.pop_front();
                }
                self.network_entries.push_back(NetworkRecord {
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
                });
            }
            "Network.responseReceived" => {
                let req_id = p.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
                let rs = p.get("response").unwrap_or(&Value::Null);
                let status = rs
                    .get("status")
                    .and_then(|v| v.as_u64())
                    .map(|s| s.min(u16::MAX as u64) as u16);
                let status_text = rs
                    .get("statusText")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let mime_type = rs
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let resp_headers = rs.get("headers").cloned().unwrap_or_else(|| json!({}));
                let resource_type = p
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ts = p.get("timestamp").and_then(|v| v.as_f64());

                if let Some(rec) = self
                    .network_entries
                    .iter_mut()
                    .rev()
                    .find(|r| !req_id.is_empty() && r.request_id == req_id)
                {
                    rec.status = status;
                    rec.status_text = status_text;
                    rec.mime_type = mime_type;
                    rec.response_headers = resp_headers;
                    if !resource_type.is_empty() {
                        rec.resource_type = resource_type;
                    }
                    if let Some(t) = ts {
                        if rec.started_ts > 0.0 {
                            rec.duration_ms = Some(((t - rec.started_ts) * 1000.0).max(0.0));
                        }
                    }
                } else {
                    while self.network_entries.len() >= MAX_NETWORK_ENTRIES {
                        self.network_entries.pop_front();
                    }
                    self.network_entries.push_back(NetworkRecord {
                        request_id: req_id.to_string(),
                        url: rs
                            .get("url")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        method: String::new(),
                        resource_type: if resource_type.is_empty() {
                            "Other".into()
                        } else {
                            resource_type
                        },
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
                    });
                }
            }
            "Network.loadingFinished" => {
                let req_id = p.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
                let ts = p.get("timestamp").and_then(|v| v.as_f64());
                if let Some(rec) = self
                    .network_entries
                    .iter_mut()
                    .rev()
                    .find(|r| !req_id.is_empty() && r.request_id == req_id)
                {
                    rec.finished = true;
                    if let Some(t) = ts {
                        if rec.started_ts > 0.0 {
                            rec.duration_ms = Some(((t - rec.started_ts) * 1000.0).max(0.0));
                        }
                    }
                }
            }
            "Network.loadingFailed" => {
                let req_id = p.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
                let err_text = p
                    .get("errorText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("loading failed")
                    .to_string();
                let ts = p.get("timestamp").and_then(|v| v.as_f64());
                let resource_type = p
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Other")
                    .to_string();
                if let Some(rec) = self
                    .network_entries
                    .iter_mut()
                    .rev()
                    .find(|r| !req_id.is_empty() && r.request_id == req_id)
                {
                    rec.failed = true;
                    rec.finished = true;
                    rec.error_text = Some(err_text);
                    if let Some(t) = ts {
                        if rec.started_ts > 0.0 {
                            rec.duration_ms = Some(((t - rec.started_ts) * 1000.0).max(0.0));
                        }
                    }
                } else {
                    while self.network_entries.len() >= MAX_NETWORK_ENTRIES {
                        self.network_entries.pop_front();
                    }
                    self.network_entries.push_back(NetworkRecord {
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
                    });
                }
            }
            "Page.javascriptDialogOpening" => {
                while self.dialogs.len() >= MAX_DIALOG_ENTRIES {
                    self.dialogs.pop_front();
                }
                self.dialogs.push_back(json!({
                    "type": p.get("type").and_then(|v| v.as_str()).unwrap_or("alert"),
                    "message": p.get("message").and_then(|v| v.as_str()).unwrap_or(""),
                    "default_prompt": p.get("defaultPrompt").and_then(|v| v.as_str()).unwrap_or(""),
                    "url": p.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                    "timestamp_ms": nola_types::now_ms()
                }));
            }
            _ => {
                while self.events.len() >= MAX_CDP_BUFFERED_EVENTS {
                    self.events.pop_front();
                }
                self.events.push_back(ev);
            }
        }
    }

    fn query_console(
        &mut self,
        level: Option<&str>,
        filter: Option<&str>,
        limit: usize,
        clear: bool,
    ) -> (Vec<Value>, usize) {
        let total = self.console_entries.len();
        let level_norm = level.map(normalize_console_level);
        let filter_lc = filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());

        let mut matched: Vec<Value> = self
            .console_entries
            .iter()
            .filter(|entry| {
                if let Some(ref want_lvl) = level_norm {
                    let got = entry
                        .get("level")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !got.eq_ignore_ascii_case(want_lvl) {
                        return false;
                    }
                }
                if let Some(ref sub) = filter_lc {
                    let txt = entry.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    let desc = entry
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let url = entry.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    if !txt.to_ascii_lowercase().contains(sub)
                        && !desc.to_ascii_lowercase().contains(sub)
                        && !url.to_ascii_lowercase().contains(sub)
                    {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        if matched.len() > limit {
            matched = matched.split_off(matched.len() - limit);
        }
        if clear {
            self.console_entries.clear();
        }
        (matched, total)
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
        let total = self.network_entries.len();
        let url_lc = url_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let method_uc = method_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());
        let rtype_lc = resource_type_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());

        let mut matched: Vec<Value> = self
            .network_entries
            .iter()
            .filter(|rec| {
                if failed_only && !(rec.failed || rec.status.is_some_and(|s| s >= 400)) {
                    return false;
                }
                if let Some(ms) = min_status {
                    if !rec.status.is_some_and(|s| s >= ms) {
                        return false;
                    }
                }
                if let Some(ref sub) = url_lc {
                    if !rec.url.to_ascii_lowercase().contains(sub) {
                        return false;
                    }
                }
                if let Some(ref m) = method_uc {
                    if !rec.method.eq_ignore_ascii_case(m) {
                        return false;
                    }
                }
                if let Some(ref rt) = rtype_lc {
                    if !rec.resource_type.eq_ignore_ascii_case(rt) {
                        return false;
                    }
                }
                true
            })
            .map(NetworkRecord::to_json)
            .collect();
        if matched.len() > limit {
            matched = matched.split_off(matched.len() - limit);
        }
        if clear {
            self.network_entries.clear();
        }
        (matched, total)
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
    fn connect(ws_url: &str) -> Result<Self, String> {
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

        let mut sock = Self {
            ws_url: ws_url.to_string(),
            stream,
            rx_buf: leftover,
            rx_pos: 0,
            next_id: 0,
            mask_seed: (nola_types::now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A,
            buffers: CdpEventBuffers::default(),
            stealth_installed: false,
        };
        // Enable baseline domains once on connect so console/network/dialog events buffer persistently!
        let _ = sock.send_cmd("Page.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Runtime.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Log.enable", json!({}), None, Duration::from_secs(3));
        let _ = sock.send_cmd("Network.enable", json!({}), None, Duration::from_secs(3));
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

    fn eval_value(
        &mut self,
        expression: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let res = self.send_cmd(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true
            }),
            cancel,
            DEFAULT_CDP_OP_TIMEOUT,
        )?;
        Ok(res
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }
}

// ============================================================================
// JS Helpers: Ref ID Scanner (Shadow DOM + Same-Origin iframe) & SoM Overlay
// ============================================================================

/// Scans visible interactive elements across document + open Shadow DOM + same-origin iframes,
/// populates `window.__nolaRefs = { e1: el, ... }`, and returns a compact structured snapshot.
const SNAPSHOT_AND_INDEX_JS: &str = r#"(() => {
    const MAX_REFS = 150;
    const refs = {};
    const elements = [];
    let counter = 0;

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
                if (isVisible(el, r)) {
                    counter += 1;
                    const ref = 'e' + counter;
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
                    if (el.id) item.id = el.id;
                    if (tag === 'input' || tag === 'textarea' || tag === 'select') {
                        item.type = el.type || tag;
                        if (typeof el.value === 'string' && el.type !== 'password') {
                            item.value = el.value.slice(0, 80);
                        }
                        if (el.type === 'checkbox' || el.type === 'radio') item.checked = !!el.checked;
                    }
                    if (el.isContentEditable) item.contentEditable = true;
                    if (el.disabled || el.getAttribute('aria-disabled') === 'true') item.disabled = true;
                    if (framePath) item.frame = framePath;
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
                        walk(doc, frameOffsetX + fr.left, frameOffsetY + fr.top, (framePath ? framePath + '>' : '') + (el.id || el.name || 'iframe'));
                    }
                } catch (_) {}
            }
        }
    }

    walk(document, 0, 0, '');
    window.__nolaRefs = refs;
    const vw = window.innerWidth || 0;
    const vh = window.innerHeight || 0;
    return {
        url: location.href,
        title: document.title,
        viewport: { width: vw, height: vh, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) },
        text: (document.body?.innerText || '').slice(0, 12000),
        element_count: elements.length,
        elements,
        // Backwards-compatible alias for callers expecting `links`
        links: elements.slice(0, 80).map((e, i) => ({ idx: i, ref: e.ref, tag: e.tag, text: e.name, id: e.id || '' }))
    };
})()"#;

/// Draws Set-of-Mark numbered bounding boxes (`e1`, `e2`, ...) for `window.__nolaRefs`.
const SOM_SHOW_OVERLAY_JS: &str = r#"(() => {
    const old = document.getElementById('__nola_som_overlay');
    if (old) old.remove();
    const refs = window.__nolaRefs || {};
    const host = document.createElement('div');
    host.id = '__nola_som_overlay';
    host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';
    function computeFrameOffset(el, fallbackX, fallbackY) {
        let ox = 0, oy = 0;
        let win = el.ownerDocument?.defaultView;
        let walked = false;
        try {
            while (win && win !== window) {
                const fe = win.frameElement;
                if (!fe) break;
                const fr = fe.getBoundingClientRect();
                ox += fr.left;
                oy += fr.top;
                walked = true;
                win = win.parent;
            }
        } catch (_) {}
        return walked ? { ox, oy } : { ox: fallbackX || 0, oy: fallbackY || 0 };
    }
    let count = 0;
    for (const [ref, entry] of Object.entries(refs)) {
        const el = entry && entry.el ? entry.el : entry;
        if (!el || !el.isConnected || !el.getBoundingClientRect) continue;
        const r = el.getBoundingClientRect();
        const off = computeFrameOffset(el, entry?.frameOffsetX, entry?.frameOffsetY);
        const left = off.ox + r.left;
        const top = off.oy + r.top;
        const right = left + r.width;
        const bottom = top + r.height;
        if (r.width < 2 || r.height < 2 || bottom < 0 || top > window.innerHeight || right < 0 || left > window.innerWidth) continue;
        const box = document.createElement('div');
        box.style.cssText = `position:fixed;left:${left}px;top:${top}px;width:${r.width}px;height:${r.height}px;border:2px solid #e11d48;border-radius:3px;box-sizing:border-box;`;
        const tag = document.createElement('span');
        tag.textContent = ref;
        tag.style.cssText = 'position:absolute;left:-2px;top:-16px;background:#e11d48;color:#fff;font:700 10px/14px monospace;padding:0 3px;border-radius:2px;';
        box.appendChild(tag);
        host.appendChild(box);
        count += 1;
    }
    document.documentElement.appendChild(host);
    return count;
})()"#;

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
            function liveFrameOffset(el, fallbackX, fallbackY) {{
                let ox = 0, oy = 0;
                let win = el.ownerDocument?.defaultView;
                let walked = false;
                try {{
                    while (win && win !== window) {{
                        const fe = win.frameElement;
                        if (!fe) break;
                        const fr = fe.getBoundingClientRect();
                        ox += fr.left;
                        oy += fr.top;
                        walked = true;
                        win = win.parent;
                    }}
                }} catch (_) {{}}
                return walked ? {{ ox, oy }} : {{ ox: fallbackX || 0, oy: fallbackY || 0 }};
            }}
            if (refId && window.__nolaRefs && window.__nolaRefs[refId]) {{
                const entry = window.__nolaRefs[refId];
                const el = entry && entry.el ? entry.el : entry;
                if (el && el.isConnected) {{
                    const off = liveFrameOffset(el, entry?.frameOffsetX, entry?.frameOffsetY);
                    return {{ el, ox: off.ox, oy: off.oy }};
                }}
            }}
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
                                    const fx = cur.ox + fr.left;
                                    const fy = cur.oy + fr.top;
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
            e.scrollIntoView({{ block: 'center', inline: 'center' }});
            let ox = 0, oy = 0, walked = false;
            try {{
                let win = e.ownerDocument?.defaultView;
                while (win && win !== window) {{
                    const fe = win.frameElement;
                    if (!fe) break;
                    const fr = fe.getBoundingClientRect();
                    ox += fr.left;
                    oy += fr.top;
                    walked = true;
                    win = win.parent;
                }}
            }} catch (_) {{}}
            if (!walked) {{ ox = hit.ox || 0; oy = hit.oy || 0; }}
            const r = e.getBoundingClientRect();
            if (r.width < 1 && r.height < 1) return {{ ok: false, error: 'element has zero size / is hidden' }};
            return {{
                ok: true,
                x: ox + r.left + r.width / 2,
                y: oy + r.top + r.height / 2,
                left: ox + r.left,
                top: oy + r.top,
                width: r.width,
                height: r.height,
                tag: e.tagName.toLowerCase(),
                isContentEditable: !!e.isContentEditable
            }};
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

#[cfg(unix)]
fn browser_child_exited_without_reap(pid: libc::pid_t) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    #[cfg(target_os = "linux")]
    let exited_pid = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let exited_pid = info.si_pid;
    rc == 0 && exited_pid == pid
}

fn terminate_browser_child(ch: &mut Child) {
    #[cfg(unix)]
    {
        let pgid = ch.id() as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            let grace_deadline = Instant::now() + Duration::from_millis(250);
            while Instant::now() < grace_deadline {
                if browser_child_exited_without_reap(pgid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            // Terminate the entire browser process group (renderer/GPU/utility helpers)
            // before reaping `ch` so the PGID cannot be recycled prematurely.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = ch.kill();
    let _ = ch.wait();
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

    pub fn status(&self) -> Value {
        let mut g = self.session.lock().unwrap();
        if let Some(s) = g.as_mut() {
            if !s.is_alive() {
                *g = None;
            }
        }
        match g.as_ref() {
            Some(s) => json!({
                "running": true,
                "cdp_endpoint": format!("http://127.0.0.1:{}", s.cdp_port),
                "active_target_id": s.active_target_id,
                "persistent_profile": s.persistent_profile,
                "cdp_connected": s.cdp.is_some(),
                "native_bridge": self.native_bridge.status()
            }),
            None => json!({
                "running": false,
                "native_bridge": self.native_bridge.status()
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
            .arg("--disable-blink-features=AutomationControlled")
            .arg("--disable-gpu");
        if should_pass_no_sandbox() {
            cmd.arg("--no-sandbox");
        }
        if headless {
            // A disposable macOS profile can stall on its first navigation waiting
            // for Keychain access. Keep named profiles on the system credential store.
            #[cfg(target_os = "macos")]
            if !persistent_profile {
                cmd.arg("--use-mock-keychain");
            }
            cmd.arg("--headless=new");
        }
        cmd.arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let child = cmd.spawn().map_err(|e| {
            if !persistent_profile {
                let _ = fs::remove_dir_all(&profile_dir);
            }
            format!("failed to launch {bin}: {e}")
        })?;

        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| e.to_string())?;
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
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .map_err(|e| format!("cdp list failed: {e}"))?;
        let tabs: Vec<Value> = resp.json().map_err(|e| e.to_string())?;
        Ok(tabs
            .into_iter()
            .filter(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
            .collect())
    }

    fn switch_page(&self, args: &Value) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        if tabs.is_empty() {
            return Err("no active browser page targets".into());
        }
        let target_id_arg = args.get("target_id").and_then(|v| v.as_str());
        let index_arg = args
            .get("tab_index")
            .or_else(|| args.get("index"))
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        let url_sub = args
            .get("url_substring")
            .or_else(|| args.get("url"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let found = if let Some(tid) = target_id_arg {
            tabs.iter()
                .enumerate()
                .find(|(_, t)| t.get("id").and_then(|v| v.as_str()) == Some(tid))
        } else if let Some(idx) = index_arg {
            tabs.get(idx).map(|t| (idx, t))
        } else if let Some(sub) = url_sub {
            let sub_lc = sub.to_ascii_lowercase();
            tabs.iter().enumerate().find(|(_, t)| {
                let u = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                u.to_ascii_lowercase().contains(&sub_lc)
                    || title.to_ascii_lowercase().contains(&sub_lc)
            })
        } else {
            return Err(
                "switch_page requires 'tab_index' (or 'index'), 'url_substring' (or 'url'), or 'target_id'"
                    .into(),
            );
        };

        let Some((idx, tab)) = found else {
            return Err(format!(
                "no matching browser page found among {} open tab(s)",
                tabs.len()
            ));
        };
        let tid = tab
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "selected tab missing id".to_string())?
            .to_string();
        let port = self.cdp_port()?;
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?;
        let _ = client
            .get(format!("http://127.0.0.1:{port}/json/activate/{tid}"))
            .send();
        self.set_active_target_id(Some(tid.clone()));
        Ok(json!({
            "ok": true,
            "index": idx,
            "target_id": tid,
            "url": tab.get("url").and_then(|v| v.as_str()).unwrap_or(""),
            "title": tab.get("title").and_then(|v| v.as_str()).unwrap_or("")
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
            .and_then(|tid| {
                tabs.iter()
                    .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid))
            })
            .or_else(|| tabs.first())
            .ok_or_else(|| "no active browser page target".to_string())?;

        if let Some(tid) = chosen.get("id").and_then(|v| v.as_str()) {
            self.set_active_target_id(Some(tid.to_string()));
        }
        chosen
            .get("webSocketDebuggerUrl")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| "selected browser tab missing webSocketDebuggerUrl".to_string())
    }

    fn new_tab(&self, url: &str, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let ws_url = self.resolve_active_ws_url()?;
        let new_tid = {
            let mut g = self.session.lock().unwrap();
            let session = g.as_mut().ok_or_else(|| {
                "browser is not running; call browser with action='start' first".to_string()
            })?;
            let needs_reconnect = session.cdp.as_ref().is_none_or(|c| c.ws_url != ws_url);
            if needs_reconnect {
                session.cdp = Some(CdpSocket::connect(&ws_url)?);
            }
            let sock = session.cdp.as_mut().unwrap();
            let res = sock.send_cmd(
                "Target.createTarget",
                json!({ "url": url }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            let tid = res
                .get("targetId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
                .to_string();
            let _ = sock.send_cmd(
                "Target.activateTarget",
                json!({ "targetId": tid }),
                cancel,
                Duration::from_secs(3),
            );
            tid
        };
        self.set_active_target_id(Some(new_tid.clone()));
        Ok(json!({
            "ok": true,
            "target_id": new_tid,
            "url": url
        }))
    }

    fn close_tab(
        &self,
        target_id: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        let active = self.active_target_id();
        let tid = target_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or(active.clone())
            .or_else(|| {
                tabs.first()
                    .and_then(|t| t.get("id").and_then(|v| v.as_str()))
                    .map(ToString::to_string)
            })
            .ok_or_else(|| "no active browser tab to close".to_string())?;

        let ws_url = self.resolve_active_ws_url()?;
        {
            let mut g = self.session.lock().unwrap();
            let session = g.as_mut().ok_or_else(|| {
                "browser is not running; call browser with action='start' first".to_string()
            })?;
            let needs_reconnect = session.cdp.as_ref().is_none_or(|c| c.ws_url != ws_url);
            if needs_reconnect {
                session.cdp = Some(CdpSocket::connect(&ws_url)?);
            }
            let sock = session.cdp.as_mut().unwrap();
            let res = sock.send_cmd(
                "Target.closeTarget",
                json!({ "targetId": tid }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            if res.get("success") == Some(&Value::Bool(false)) {
                return Err(format!("failed to close browser tab '{tid}'"));
            }
            if session.active_target_id.as_deref() == Some(tid.as_str()) {
                session.active_target_id = None;
                session.cdp = None;
            }
        }
        let next_active = self
            .list_tabs()
            .ok()
            .and_then(|remaining| {
                remaining
                    .into_iter()
                    .find_map(|t| t.get("id").and_then(|v| v.as_str()).map(ToString::to_string))
            });
        if self.active_target_id().is_none() {
            self.set_active_target_id(next_active.clone());
        }
        Ok(json!({
            "ok": true,
            "closed_target_id": tid,
            "active_target_id": self.active_target_id()
        }))
    }

    /// Run a CDP action over the persistent native Rust WebSocket connection.
    /// Only read-only inspection actions auto-retry once on WebSocket drop; mutating
    /// actions clear the stale socket and return the error without blind re-execution.
    fn execute_cdp_action(
        &self,
        op: &str,
        params: &Value,
        workspace_root: &Path,
        screenshot_out: Option<&Path>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let ws_url = self.resolve_active_ws_url()?;
        let mut g = self.session.lock().unwrap();
        let session = g
            .as_mut()
            .ok_or_else(|| "browser is not running; call browser with action='start' first".to_string())?;

        let needs_reconnect = session
            .cdp
            .as_ref()
            .is_none_or(|c| c.ws_url != ws_url);
        if needs_reconnect {
            session.cdp = Some(CdpSocket::connect(&ws_url)?);
        }

        let res = {
            let sock = session.cdp.as_mut().unwrap();
            run_cdp_op(sock, op, params, workspace_root, screenshot_out, cancel)
        };
        match res {
            Ok(v) => Ok(v),
            Err(first_err)
                if !first_err.contains("cancelled")
                    && (first_err.contains("ws ")
                        || first_err.contains("closed")
                        || first_err.contains("Broken pipe")) =>
            {
                session.cdp = None;
                if is_idempotent_read_cdp_op(op) {
                    // Transparent single reconnect ONLY for read-only inspection actions
                    session.cdp = Some(CdpSocket::connect(&ws_url)?);
                    let sock = session.cdp.as_mut().unwrap();
                    run_cdp_op(sock, op, params, workspace_root, screenshot_out, cancel)
                } else {
                    Err(first_err)
                }
            }
            Err(e) => Err(e),
        }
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
    let ref_id = params
        .get("ref")
        .or_else(|| params.get("ref_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let selector = params
        .get("selector")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match op {
        "navigate" => {
            let url = params
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "browser navigate requires 'url'".to_string())?;
            let wait_until = params
                .get("wait_until")
                .and_then(|v| v.as_str())
                .unwrap_or("load");
            let timeout_ms = params
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(10_000)
                .clamp(200, 30_000);
            let prev_url = sock
                .eval_value("location.href", cancel)
                .ok()
                .and_then(|v| v.as_str().map(ToString::to_string))
                .unwrap_or_default();
            // Clear stale page lifecycle events so we never mistake a previous load for this one
            sock.buffers.events.retain(|ev| {
                !matches!(
                    ev.get("method").and_then(|v| v.as_str()),
                    Some(
                        "Page.loadEventFired"
                            | "Page.domContentEventFired"
                            | "Page.frameStoppedLoading"
                    )
                )
            });
            let nav = sock.send_cmd(
                "Page.navigate",
                json!({ "url": url }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            if let Some(err_text) = nav
                .get("errorText")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Err(format!("browser navigate failed ({url}): {err_text}"));
            }
            let same_document = nav.get("loaderId").is_none();
            if wait_until != "none" && !same_document {
                let target_event = if wait_until == "domcontentloaded" {
                    "Page.domContentEventFired"
                } else {
                    "Page.loadEventFired"
                };
                let target_state = if wait_until == "domcontentloaded" {
                    "interactive"
                } else {
                    "complete"
                };
                let started = Instant::now();
                let deadline = started + Duration::from_millis(timeout_ms);
                while Instant::now() < deadline {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err("browser navigate cancelled".into());
                    }
                    sock.drain_events(Duration::from_millis(60), cancel);
                    let saw_event = sock.buffers.events.iter().any(|ev| {
                        let m = ev.get("method").and_then(|v| v.as_str()).unwrap_or("");
                        m == target_event
                            || (wait_until == "domcontentloaded" && m == "Page.loadEventFired")
                    });
                    if saw_event {
                        break;
                    }
                    // Fallback check only after URL changes or 150ms elapsed to avoid racing previous page's readyState
                    if started.elapsed() >= Duration::from_millis(150) {
                        let cur = sock
                            .eval_value("location.href", cancel)
                            .ok()
                            .and_then(|v| v.as_str().map(ToString::to_string))
                            .unwrap_or_default();
                        let url_changed = !cur.is_empty() && cur != prev_url;
                        if url_changed || started.elapsed() >= Duration::from_millis(500) {
                            let ready = sock
                                .eval_value("document.readyState", cancel)
                                .ok()
                                .and_then(|v| v.as_str().map(ToString::to_string))
                                .unwrap_or_default();
                            if ready == "complete"
                                || (target_state == "interactive" && ready == "interactive")
                            {
                                break;
                            }
                        }
                    }
                }
            }
            let title = sock
                .eval_value("document.title", cancel)
                .ok()
                .and_then(|v| v.as_str().map(ToString::to_string))
                .unwrap_or_default();
            let current_url = sock
                .eval_value("location.href", cancel)
                .ok()
                .and_then(|v| v.as_str().map(ToString::to_string))
                .unwrap_or_else(|| url.to_string());
            Ok(json!({
                "ok": true,
                "url": current_url,
                "title": title,
                "frameId": nav.get("frameId")
            }))
        }
        "go_back" => {
            let hist = sock.send_cmd("Page.getNavigationHistory", json!({}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            let idx = hist.get("currentIndex").and_then(|v| v.as_i64()).unwrap_or(0);
            let entries = hist.get("entries").and_then(|v| v.as_array());
            if idx <= 0 {
                return Ok(json!({"ok": false, "error": "no previous history entry"}));
            }
            if let Some(entry_id) = entries
                .and_then(|arr| arr.get((idx - 1) as usize))
                .and_then(|e| e.get("id"))
                .and_then(|v| v.as_i64())
            {
                sock.send_cmd("Page.navigateToHistoryEntry", json!({"entryId": entry_id}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                Ok(json!({"ok": true, "direction": "back"}))
            } else {
                Ok(json!({"ok": false, "error": "previous history entry unavailable"}))
            }
        }
        "go_forward" => {
            let hist = sock.send_cmd("Page.getNavigationHistory", json!({}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            let idx = hist.get("currentIndex").and_then(|v| v.as_i64()).unwrap_or(0);
            let entries = hist.get("entries").and_then(|v| v.as_array());
            if let Some(entry_id) = entries
                .and_then(|arr| arr.get((idx + 1) as usize))
                .and_then(|e| e.get("id"))
                .and_then(|v| v.as_i64())
            {
                sock.send_cmd("Page.navigateToHistoryEntry", json!({"entryId": entry_id}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                Ok(json!({"ok": true, "direction": "forward"}))
            } else {
                Ok(json!({"ok": false, "error": "no forward history entry"}))
            }
        }
        "reload" => {
            let ignore_cache = params.get("ignore_cache").and_then(|v| v.as_bool()).unwrap_or(false);
            sock.send_cmd("Page.reload", json!({"ignoreCache": ignore_cache}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({"ok": true, "reloaded": true}))
        }
        "handle_dialog" => {
            let accept = params.get("accept").and_then(|v| v.as_bool()).unwrap_or(true);
            let mut p = json!({ "accept": accept });
            if let Some(txt) = params.get("prompt_text").and_then(|v| v.as_str()) {
                p["promptText"] = json!(txt);
            }
            sock.send_cmd("Page.handleJavaScriptDialog", p, cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({"ok": true, "accept": accept}))
        }
        "snapshot" => {
            let snap = sock.eval_value(SNAPSHOT_AND_INDEX_JS, cancel)?;
            Ok(snap)
        }
        "click" => {
            let button = params.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let click_count = params
                .get("click_count")
                .or_else(|| params.get("clicks"))
                .and_then(|v| v.as_i64())
                .unwrap_or(1)
                .clamp(1, 3);
            let (x, y, meta_tag) = if let (Some(px), Some(py)) = (
                params.get("x").and_then(|v| v.as_f64()),
                params.get("y").and_then(|v| v.as_f64()),
            ) {
                (px, py, "coordinate".to_string())
            } else {
                let info = sock.eval_value(&resolve_center_js(ref_id, selector), cancel)?;
                if info.get("ok") != Some(&Value::Bool(true)) {
                    return Ok(info);
                }
                (
                    info.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    info.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    info.get("tag").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            };
            sock.send_cmd(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x, "y": y}),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            sock.send_cmd(
                "Input.dispatchMouseEvent",
                json!({"type": "mousePressed", "x": x, "y": y, "button": button, "clickCount": click_count}),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            sock.send_cmd(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseReleased", "x": x, "y": y, "button": button, "clickCount": click_count}),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": meta_tag, "button": button, "click_count": click_count}))
        }
        "type_text" | "type" => {
            let text = params
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let clear = params.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
            let submit = params.get("submit").and_then(|v| v.as_bool()).unwrap_or(false);

            if ref_id.is_some() || selector.is_some() {
                let info = sock.eval_value(&resolve_center_js(ref_id, selector), cancel)?;
                if info.get("ok") != Some(&Value::Bool(true)) {
                    return Ok(info);
                }
                let x = info.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = info.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                // Real click focuses controlled inputs & contenteditable editors reliably
                sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                if clear {
                    let finder = resolve_element_js(ref_id, selector);
                    let clear_js = format!(
                        r#"(() => {{
                            const e = {finder};
                            if (!e) return false;
                            e.focus();
                            if ('select' in e && typeof e.select === 'function') {{ e.select(); }}
                            else if (e.isContentEditable) {{
                                const r = document.createRange();
                                r.selectNodeContents(e);
                                const s = window.getSelection();
                                s.removeAllRanges();
                                s.addRange(r);
                            }}
                            return true;
                        }})()"#
                    );
                    let _ = sock.eval_value(&clear_js, cancel);
                    let _ = sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Backspace", "code": "Backspace", "windowsVirtualKeyCode": 8}), cancel, DEFAULT_CDP_OP_TIMEOUT);
                    let _ = sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Backspace", "code": "Backspace", "windowsVirtualKeyCode": 8}), cancel, DEFAULT_CDP_OP_TIMEOUT);
                }
            }
            if !text.is_empty() {
                sock.send_cmd("Input.insertText", json!({ "text": text }), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            }
            if submit {
                sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r"}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
                sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            }
            Ok(json!({"ok": true, "typed_len": text.chars().count(), "submitted": submit}))
        }
        "upload_file" => {
            let mut raw_paths: Vec<String> = Vec::new();
            if let Some(p) = params.get("path").and_then(|v| v.as_str()) {
                if !p.trim().is_empty() {
                    raw_paths.push(p.trim().to_string());
                }
            }
            if let Some(arr) = params.get("paths").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(p) = item.as_str() {
                        if !p.trim().is_empty() {
                            raw_paths.push(p.trim().to_string());
                        }
                    }
                }
            }
            if raw_paths.is_empty() {
                return Err("browser upload_file requires 'path' or 'paths'".into());
            }
            let mut verified_files = Vec::with_capacity(raw_paths.len());
            for raw in &raw_paths {
                let candidate = {
                    let p = Path::new(raw);
                    if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        workspace_root.join(p)
                    }
                };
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
            let _ = sock.send_cmd("DOM.enable", json!({}), cancel, DEFAULT_CDP_OP_TIMEOUT);
            let _ = sock.send_cmd("DOM.getDocument", json!({"depth": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT);
            let finder = resolve_element_js(ref_id, selector);
            let eval_res = sock.send_cmd(
                "Runtime.evaluate",
                json!({ "expression": finder, "returnByValue": false }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            let Some(object_id) = eval_res.pointer("/result/objectId").and_then(|v| v.as_str()) else {
                return Ok(json!({"ok": false, "error": "file input element not found"}));
            };
            sock.send_cmd(
                "DOM.setFileInputFiles",
                json!({ "objectId": object_id, "files": verified_files }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            Ok(json!({"ok": true, "files": verified_files}))
        }
        "eval" => {
            let expr = params
                .get("expression")
                .or_else(|| params.get("script"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let val = sock.eval_value(expr, cancel)?;
            Ok(json!({"ok": true, "value": val}))
        }
        "scroll" => {
            let dy = params.get("delta_y").and_then(|v| v.as_i64()).unwrap_or(0);
            let dx = params.get("delta_x").and_then(|v| v.as_i64()).unwrap_or(0);
            let js = format!("(()=>{{window.scrollBy({dx},{dy});return {{ok:true,scrollX:Math.round(window.scrollX),scrollY:Math.round(window.scrollY)}};}})()");
            sock.eval_value(&js, cancel)
        }
        "press_key" => {
            let raw_key = params.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let spec = resolve_key_spec(raw_key, params.get("modifiers"))?;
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
            sock.send_cmd("Input.dispatchKeyEvent", down, cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            sock.send_cmd("Input.dispatchKeyEvent", up, cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({
                "ok": true,
                "key": spec.key,
                "code": spec.code,
                "windowsVirtualKeyCode": spec.vk,
                "modifiers": spec.modifiers
            }))
        }
        "hover" => {
            let info = sock.eval_value(&resolve_center_js(ref_id, selector), cancel)?;
            if info.get("ok") != Some(&Value::Bool(true)) {
                return Ok(info);
            }
            let x = info.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let y = info.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
            sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": info.get("tag")}))
        }
        "drag" => {
            let src_ref = params.get("source_ref").or_else(|| params.get("ref")).and_then(|v| v.as_str());
            let src_sel = params.get("source_selector").or_else(|| params.get("selector")).and_then(|v| v.as_str());
            let dst_ref = params.get("target_ref").and_then(|v| v.as_str());
            let dst_sel = params.get("target_selector").or_else(|| params.get("to_selector")).and_then(|v| v.as_str());
            let c1 = sock.eval_value(&resolve_center_js(src_ref, src_sel), cancel)?;
            if c1.get("ok") != Some(&Value::Bool(true)) {
                return Ok(c1);
            }
            let c2 = sock.eval_value(&resolve_center_js(dst_ref, dst_sel), cancel)?;
            if c2.get("ok") != Some(&Value::Bool(true)) {
                return Ok(c2);
            }
            let (x1, y1) = (c1["x"].as_f64().unwrap_or(0.0), c1["y"].as_f64().unwrap_or(0.0));
            let (x2, y2) = (c2["x"].as_f64().unwrap_or(0.0), c2["y"].as_f64().unwrap_or(0.0));
            sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x1, "y": y1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mousePressed", "x": x1, "y": y1, "button": "left", "clickCount": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            for s in 1..=5 {
                let ix = x1 + (x2 - x1) * (s as f64) / 5.0;
                let iy = y1 + (y2 - y1) * (s as f64) / 5.0;
                sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": ix, "y": iy, "buttons": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            }
            sock.send_cmd("Input.dispatchMouseEvent", json!({"type": "mouseReleased", "x": x2, "y": y2, "button": "left", "clickCount": 1}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({"ok": true, "from": [x1, y1], "to": [x2, y2]}))
        }
        "select_option" => {
            let finder = resolve_element_js(ref_id, selector);
            let val_json = serde_json::to_string(&params.get("value").and_then(|v| v.as_str())).unwrap_or_else(|_| "null".into());
            let lbl_json = serde_json::to_string(&params.get("label").or_else(|| params.get("text")).and_then(|v| v.as_str())).unwrap_or_else(|_| "null".into());
            let js = format!(
                r#"(() => {{
                    const e = {finder};
                    if (!e || e.tagName.toLowerCase() !== 'select') return {{ok:false, error:'select element not found'}};
                    const targetVal = {val_json};
                    const targetLbl = {lbl_json};
                    let matched = null;
                    for (const opt of Array.from(e.options)) {{
                        if ((targetVal !== null && opt.value === targetVal) || (targetLbl !== null && opt.text.trim() === targetLbl)) {{
                            e.value = opt.value;
                            matched = {{value: opt.value, label: opt.text}};
                            break;
                        }}
                    }}
                    if (!matched) return {{ok:false, error:'matching option not found'}};
                    e.dispatchEvent(new Event('input', {{bubbles:true}}));
                    e.dispatchEvent(new Event('change', {{bubbles:true}}));
                    return {{ok:true, selected: matched}};
                }})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "set_checked" => {
            let finder = resolve_element_js(ref_id, selector);
            let checked = params.get("checked").and_then(|v| v.as_bool()).unwrap_or(true);
            let js = format!(
                r#"(() => {{
                    const e = {finder};
                    if (!e) return {{ok:false, error:'checkbox/radio element not found'}};
                    e.checked = {checked};
                    e.dispatchEvent(new Event('input', {{bubbles:true}}));
                    e.dispatchEvent(new Event('change', {{bubbles:true}}));
                    return {{ok:true, checked: !!e.checked}};
                }})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "wait_for" => {
            let sel = params.get("selector").and_then(|v| v.as_str());
            let txt = params.get("text").and_then(|v| v.as_str());
            let url_contains = params
                .get("url_contains")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let hidden = params
                .get("hidden")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let network_idle = params
                .get("network_idle")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let timeout_ms = params
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(5000)
                .clamp(100, 30_000);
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
                            if (!el) {{
                                selOk = true;
                            }} else {{
                                const r = el.getBoundingClientRect();
                                const cs = window.getComputedStyle(el);
                                selOk = !cs || cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') === 0 || (r.width < 1 && r.height < 1);
                            }}
                        }} else {{
                            selOk = Boolean(el);
                        }}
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
                        if idle_since.is_none() {
                            idle_since = Some(Instant::now());
                        }
                    } else {
                        idle_since = None;
                    }
                }
                let idle_ok = !network_idle
                    || idle_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(500));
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
            let _ = sock.send_cmd("Accessibility.enable", json!({}), cancel, DEFAULT_CDP_OP_TIMEOUT);
            let tree = sock.send_cmd("Accessibility.getFullAXTree", json!({"depth": 6}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            let mut nodes = Vec::new();
            if let Some(arr) = tree.get("nodes").and_then(|v| v.as_array()) {
                for n in arr.iter().take(250) {
                    if n.get("ignored").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    let role = n.pointer("/role/value").and_then(|v| v.as_str()).unwrap_or("");
                    let name = n.pointer("/name/value").and_then(|v| v.as_str()).unwrap_or("");
                    if !role.is_empty() || !name.is_empty() {
                        nodes.push(json!({
                            "nodeId": n.get("nodeId"),
                            "role": role,
                            "name": name.chars().take(120).collect::<String>(),
                            "value": n.pointer("/value/value")
                        }));
                    }
                }
            }
            Ok(json!({"ok": true, "node_count": nodes.len(), "nodes": nodes}))
        }
        "console_logs" => {
            let dur_ms = params
                .get("duration_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(200)
                .min(5000);
            if dur_ms > 0 {
                sock.drain_events(Duration::from_millis(dur_ms), cancel);
            }
            let level = params.get("level").and_then(|v| v.as_str());
            let filter = params
                .get("filter")
                .or_else(|| params.get("text"))
                .and_then(|v| v.as_str());
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(100)
                .clamp(1, MAX_CONSOLE_ENTRIES as u64) as usize;
            let clear = params
                .get("clear")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let (logs, total_buffered) = sock.buffers.query_console(level, filter, limit, clear);
            let dialogs: Vec<Value> = sock.buffers.dialogs.iter().cloned().collect();
            Ok(json!({
                "ok": true,
                "count": logs.len(),
                "total_buffered": total_buffered,
                "logs": logs,
                "dialogs": dialogs
            }))
        }
        "network_events" => {
            let dur_ms = params
                .get("duration_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(200)
                .min(5000);
            let resources = sock
                .eval_value(
                    "performance.getEntriesByType('resource').slice(-100).map(e=>({name:e.name,initiatorType:e.initiatorType,duration_ms:Math.round(e.duration),transferSize:e.transferSize||0,responseStatus:e.responseStatus||null}))",
                    cancel,
                )
                .unwrap_or_else(|_| json!([]));
            if dur_ms > 0 {
                sock.drain_events(Duration::from_millis(dur_ms), cancel);
            }
            let failed_only = params
                .get("failed_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let min_status = params
                .get("min_status")
                .and_then(|v| v.as_u64())
                .map(|s| s.min(u16::MAX as u64) as u16);
            let url_filter = params
                .get("filter")
                .or_else(|| params.get("url_contains"))
                .and_then(|v| v.as_str());
            let method_filter = params.get("method").and_then(|v| v.as_str());
            let resource_type_filter = params.get("resource_type").and_then(|v| v.as_str());
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(100)
                .clamp(1, MAX_NETWORK_ENTRIES as u64) as usize;
            let clear = params
                .get("clear")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let (live, total_buffered) = sock.buffers.query_network(
                failed_only,
                min_status,
                url_filter,
                method_filter,
                resource_type_filter,
                limit,
                clear,
            );
            Ok(json!({
                "ok": true,
                "resource_count": resources.as_array().map(|a| a.len()).unwrap_or(0),
                "live_count": live.len(),
                "total_buffered": total_buffered,
                "resources": resources,
                "events": live
            }))
        }
        "network_body" => {
            let request_id = params
                .get("request_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "browser network_body requires 'request_id'".to_string())?;
            let res = sock.send_cmd(
                "Network.getResponseBody",
                json!({ "requestId": request_id }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            let raw_body = res.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let base64_encoded = res
                .get("base64Encoded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let total_bytes = raw_body.len();
            let (body_slice, truncated) = truncate_utf8_bytes(raw_body, MAX_NETWORK_BODY_BYTES);
            Ok(json!({
                "ok": true,
                "request_id": request_id,
                "body": body_slice,
                "base64_encoded": base64_encoded,
                "total_bytes": total_bytes,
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
            let cookies_res = sock
                .send_cmd("Network.getCookies", json!({}), cancel, DEFAULT_CDP_OP_TIMEOUT)
                .unwrap_or_else(|_| json!({ "cookies": [] }));
            let cookies: Vec<Value> = cookies_res
                .get("cookies")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .take(200)
                        .map(|c| {
                            let val = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
                            let (preview, truncated) = truncate_utf8_bytes(val, 512);
                            json!({
                                "name": c.get("name"),
                                "value": preview,
                                "value_len": val.len(),
                                "value_truncated": truncated,
                                "domain": c.get("domain"),
                                "path": c.get("path"),
                                "httpOnly": c.get("httpOnly"),
                                "secure": c.get("secure"),
                                "sameSite": c.get("sameSite"),
                                "expires": c.get("expires")
                            })
                        })
                        .collect()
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
                            } catch (e) {
                                return { __error: String(e) };
                            }
                            return out;
                        }
                        return {
                            origin: location.origin || '',
                            localStorage: readStore(window.localStorage),
                            sessionStorage: readStore(window.sessionStorage)
                        };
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
            let reset = params
                .get("reset")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut applied = serde_json::Map::new();
            applied.insert("ok".into(), Value::Bool(true));
            if reset {
                sock.send_cmd(
                    "Emulation.clearDeviceMetricsOverride",
                    json!({}),
                    cancel,
                    DEFAULT_CDP_OP_TIMEOUT,
                )?;
                let _ = sock.send_cmd(
                    "Emulation.setEmulatedMedia",
                    json!({ "media": "", "features": [] }),
                    cancel,
                    DEFAULT_CDP_OP_TIMEOUT,
                );
                applied.insert("reset".into(), Value::Bool(true));
                return Ok(Value::Object(applied));
            }
            let width = params.get("width").and_then(|v| v.as_i64());
            let height = params.get("height").and_then(|v| v.as_i64());
            let dsf = params
                .get("device_scale_factor")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            let mobile = params
                .get("mobile")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if width.is_some() || height.is_some() {
                let w = width.unwrap_or(1280).clamp(200, 7680);
                let h = height.unwrap_or(720).clamp(200, 4320);
                sock.send_cmd(
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": w,
                        "height": h,
                        "deviceScaleFactor": dsf.clamp(0.5, 4.0),
                        "mobile": mobile
                    }),
                    cancel,
                    DEFAULT_CDP_OP_TIMEOUT,
                )?;
                applied.insert("width".into(), json!(w));
                applied.insert("height".into(), json!(h));
                applied.insert("device_scale_factor".into(), json!(dsf));
                applied.insert("mobile".into(), json!(mobile));
            }
            if let Some(scheme) = params
                .get("color_scheme")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let norm = match scheme.to_ascii_lowercase().as_str() {
                    "dark" => "dark",
                    "light" => "light",
                    "no-preference" => "no-preference",
                    other => {
                        return Err(format!(
                            "unsupported color_scheme '{other}'; expected 'dark' or 'light'"
                        ));
                    }
                };
                sock.send_cmd(
                    "Emulation.setEmulatedMedia",
                    json!({
                        "features": [{
                            "name": "prefers-color-scheme",
                            "value": norm
                        }]
                    }),
                    cancel,
                    DEFAULT_CDP_OP_TIMEOUT,
                )?;
                applied.insert("color_scheme".into(), json!(norm));
            }
            Ok(Value::Object(applied))
        }
        "screenshot" => {
            let annotate = params
                .get("annotate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let full_page = params
                .get("full_page")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut annotated_count = 0u64;
            if annotate {
                let _ = sock.eval_value(SNAPSHOT_AND_INDEX_JS, cancel);
                annotated_count = sock
                    .eval_value(SOM_SHOW_OVERLAY_JS, cancel)
                    .ok()
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
            }
            let mut cap_params = json!({ "format": "png" });
            if full_page {
                cap_params["captureBeyondViewport"] = json!(true);
                cap_params["fromSurface"] = json!(true);
            }
            let mut clipped = false;
            if ref_id.is_some() || selector.is_some() {
                let info = sock.eval_value(&resolve_center_js(ref_id, selector), cancel)?;
                if info.get("ok") != Some(&Value::Bool(true)) {
                    if annotate {
                        let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel);
                    }
                    return Ok(info);
                }
                let left = info.get("left").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let top = info.get("top").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let width = info.get("width").and_then(|v| v.as_f64()).unwrap_or(1.0).max(1.0);
                let height = info.get("height").and_then(|v| v.as_f64()).unwrap_or(1.0).max(1.0);
                cap_params["clip"] = json!({
                    "x": left.max(0.0),
                    "y": top.max(0.0),
                    "width": width,
                    "height": height,
                    "scale": 1
                });
                clipped = true;
            }
            let cap_res = sock.send_cmd(
                "Page.captureScreenshot",
                cap_params,
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            );
            if annotate {
                let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel);
            }
            let cap = cap_res?;
            let b64 = cap
                .get("data")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "CDP Page.captureScreenshot returned no data".to_string())?;
            let raw = B64
                .decode(b64)
                .map_err(|e| format!("invalid base64 screenshot from CDP: {e}"))?;
            let out_path = screenshot_out
                .ok_or_else(|| "missing screenshot output path".to_string())?;
            fs::write(out_path, &raw)
                .map_err(|e| format!("failed to write browser screenshot: {e}"))?;
            Ok(json!({
                "ok": true,
                "bytes": raw.len(),
                "annotated": annotate,
                "annotated_refs": annotated_count,
                "full_page": full_page,
                "element_clipped": clipped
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
    for candidate in [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    ] {
        if Path::new(candidate).is_file() {
            return Some(candidate.to_string());
        }
        if Command::new("which")
            .arg(candidate)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some(candidate.to_string());
        }
    }
    None
}

fn allocate_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())
}

pub struct BrowserTool;

impl ToolHandler for BrowserTool {
    fn spec(&self) -> ToolSpec {
        let mut props = match json!({
            "action": {
                "type": "string",
                "enum": [
                    "start",
                    "status",
                    "navigate",
                    "go_back",
                    "go_forward",
                    "reload",
                    "snapshot",
                    "click",
                    "type_text",
                    "type",
                    "eval",
                    "scroll",
                    "press_key",
                    "hover",
                    "drag",
                    "select_option",
                    "set_checked",
                    "upload_file",
                    "handle_dialog",
                    "wait_for",
                    "accessibility_snapshot",
                    "console_logs",
                    "network_events",
                    "network_body",
                    "inspect_element",
                    "storage",
                    "emulate",
                    "screenshot",
                    "tabs",
                    "new_tab",
                    "close_tab",
                    "switch_page",
                    "stop"
                ]
            },
            "target": {
                "type": "string",
                "enum": ["managed", "attached"],
                "description": "Execution target: 'managed' local Chromium CDP (default) or 'attached' native browser extension bridge"
            },
            "url": { "type": "string" },
            "wait_until": { "type": "string", "enum": ["load", "domcontentloaded", "none"], "description": "Navigation readiness wait for action=navigate (default 'load')" },
            "profile": { "type": "string", "description": "Optional persistent profile for action=start. Omit or leave empty for a disposable session." },
            "ref": { "type": "string", "description": "Stable interactive element ref from snapshot (e.g. 'e1', 'e12') — preferred over CSS selector" },
            "selector": { "type": "string", "description": "Optional CSS selector fallback when 'ref' is not used" },
            "x": { "type": "number", "description": "Optional viewport X coordinate for action=click" },
            "y": { "type": "number", "description": "Optional viewport Y coordinate for action=click" },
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
            "delta_y": { "type": "integer", "description": "Vertical scroll delta in pixels for action=scroll" },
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
            "headless": { "type": "boolean", "description": "Default true" }
        }) {
            props.extend(extra);
        }
        ToolSpec {
            schema: ToolSchema {
                name: "browser".into(),
                description: "Automate a managed Chromium CDP browser (persistent native WebSocket) or attached Chrome extension bridge. Workflow: start -> navigate -> snapshot (assigns stable element refs 'e1', 'e2', ... across Shadow DOM & same-origin iframes) -> click/type_text/hover/select_option/set_checked/upload_file using 'ref' (preferred), CSS 'selector', or '(x, y)' coordinates. Includes DevTools debugging actions: console_logs (with uncaught exceptions), network_events, network_body, inspect_element, storage, emulate, new_tab, close_tab, and screenshot (with annotate=true Set-of-Mark, full_page, or element clip).".into(),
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
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("status");
        let target = args
            .get("target")
            .and_then(|v| v.as_str())
            .unwrap_or("managed");

        if action == "navigate" {
            let Some(u) = args.get("url").and_then(|v| v.as_str()) else {
                return ToolExecutionResult::err_structured(
                    "missing_param",
                    "browser navigate requires 'url'",
                    None,
                );
            };
            if let Err(e) = validate_browser_url(u, ctx.network_allowed) {
                return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
            }
        }
        if action == "new_tab" {
            if let Some(u) = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "about:blank")
            {
                if let Err(e) = validate_browser_url(u, ctx.network_allowed) {
                    return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
                }
            }
        }

        if target == "attached"
            && matches!(
                action,
                "navigate"
                    | "go_back"
                    | "go_forward"
                    | "reload"
                    | "click"
                    | "type"
                    | "type_text"
                    | "eval"
                    | "screenshot"
                    | "snapshot"
                    | "scroll"
                    | "press_key"
                    | "hover"
                    | "drag"
                    | "select_option"
                    | "set_checked"
                    | "upload_file"
                    | "handle_dialog"
                    | "wait_for"
                    | "accessibility_snapshot"
                    | "console_logs"
                    | "network_events"
                    | "network_body"
                    | "inspect_element"
                    | "storage"
                    | "emulate"
                    | "tabs"
                    | "new_tab"
                    | "close_tab"
                    | "switch_page"
            )
        {
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(15_000)
                .clamp(100, 30_000);
            let mut cmd = args.clone();
            if let Some(obj) = cmd.as_object_mut() {
                obj.insert("action".into(), Value::String(action.to_string()));
                obj.insert("target".into(), Value::String("attached".into()));
            }
            return match ctx.browser.native_bridge().queue_command_cancellable(
                cmd,
                Duration::from_millis(timeout_ms),
                ctx.cancel.as_deref(),
            ) {
                Ok(v) => {
                    let payload = v.get("result").filter(|r| r.is_object()).unwrap_or(&v);
                    if payload.get("ok") == Some(&Value::Bool(false)) {
                        let msg = payload
                            .get("error")
                            .and_then(|e| e.as_str())
                            .unwrap_or("attached browser action failed")
                            .to_string();
                        ToolExecutionResult::err_structured(
                            "browser_action_failed",
                            msg,
                            Some(payload.clone()),
                        )
                    } else {
                        let mut res = ToolExecutionResult::ok_structured(
                            payload.clone(),
                            format!("Attached browser {action} completed"),
                        );
                        if action == "screenshot" {
                            let raw_b64 = payload
                                .get("image_base64")
                                .or_else(|| payload.get("data"))
                                .or_else(|| payload.get("screenshot_data_url"))
                                .or_else(|| v.get("image_base64"))
                                .or_else(|| v.get("data"))
                                .or_else(|| v.get("screenshot_data_url"))
                                .and_then(|s| s.as_str())
                                .map(|s| {
                                    s.split_once(";base64,")
                                        .map(|(_, b)| b)
                                        .unwrap_or(s)
                                        .trim()
                                });
                            if let Some(b64) = raw_b64 {
                                if let Ok(bytes) = B64.decode(b64) {
                                    res = res.with_media(vec![MediaAttachment {
                                        mime_type: "image/png".into(),
                                        filename: "attached_browser_screenshot.png".into(),
                                        sha256: sha256_hex(&bytes),
                                        raw_bytes_len: bytes.len(),
                                        bytes_base64: b64.to_string(),
                                    }]);
                                }
                            }
                        }
                        res
                    }
                }
                Err(e) => ToolExecutionResult::err_structured("attached_browser_error", e, None),
            };
        }

        match action {
            "status" => ToolExecutionResult::ok_structured(
                ctx.browser.status(),
                "Checked browser automation status",
            ),
            "start" => {
                let headless = args
                    .get("headless")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let profile = args.get("profile").and_then(Value::as_str).filter(|name| !name.trim().is_empty());
                match ctx.browser.start(headless, profile) {
                    Ok(v) => ToolExecutionResult::ok_structured(
                        v,
                        "Started managed Chromium CDP session",
                    ),
                    Err(e) => ToolExecutionResult::err_structured("browser_start_error", e, None),
                }
            }
            "stop" => {
                ToolExecutionResult::ok_structured(ctx.browser.stop(), "Stopped managed browser")
            }
            "tabs" => match ctx.browser.list_tabs() {
                Ok(tabs) => {
                    let count = tabs.len();
                    let active = ctx.browser.active_target_id();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "active_target_id": active, "tabs": tabs}),
                        format!("Listed {count} browser tab(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("browser_error", e, None),
            },
            "new_tab" => {
                let url = args
                    .get("url")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("about:blank");
                match ctx.browser.new_tab(url, ctx.cancel.as_deref()) {
                    Ok(v) => ToolExecutionResult::ok_structured(v, "Opened new browser tab"),
                    Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
                }
            }
            "close_tab" => {
                let target_id = args.get("target_id").and_then(|v| v.as_str());
                match ctx.browser.close_tab(target_id, ctx.cancel.as_deref()) {
                    Ok(v) => ToolExecutionResult::ok_structured(v, "Closed browser tab"),
                    Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
                }
            }
            "switch_page" => match ctx.browser.switch_page(&args) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Switched active browser page"),
                Err(e) => ToolExecutionResult::err_structured("browser_switch_error", e, None),
            },
            "navigate"
            | "go_back"
            | "go_forward"
            | "reload"
            | "snapshot"
            | "click"
            | "type_text"
            | "type"
            | "eval"
            | "scroll"
            | "press_key"
            | "hover"
            | "drag"
            | "select_option"
            | "set_checked"
            | "upload_file"
            | "handle_dialog"
            | "wait_for"
            | "accessibility_snapshot"
            | "console_logs"
            | "network_events"
            | "network_body"
            | "inspect_element"
            | "storage"
            | "emulate" => {
                if action == "press_key"
                    && args
                        .get("key")
                        .and_then(|v| v.as_str())
                        .is_none_or(|s| s.is_empty())
                {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "browser press_key requires non-empty 'key'",
                        None,
                    );
                }
                match ctx.browser.execute_cdp_action(
                    action,
                    &args,
                    &ctx.workspace_root,
                    None,
                    ctx.cancel.as_deref(),
                ) {
                    Ok(v) => {
                        if v.get("ok") == Some(&Value::Bool(false)) {
                            let msg = v
                                .get("error")
                                .and_then(|e| e.as_str())
                                .unwrap_or("browser action failed")
                                .to_string();
                            ToolExecutionResult::err_structured(
                                "browser_action_failed",
                                msg,
                                Some(v),
                            )
                        } else {
                            ToolExecutionResult::ok_structured(
                                v,
                                format!("Browser {action} completed"),
                            )
                        }
                    }
                    Err(e) => ToolExecutionResult::err_structured("browser_action_error", e, None),
                }
            }
            "screenshot" => {
                let out_path =
                    std::env::temp_dir().join(format!("nola-browser-shot-{}.png", new_id()));
                let exec_res = ctx.browser.execute_cdp_action(
                    "screenshot",
                    &args,
                    &ctx.workspace_root,
                    Some(&out_path),
                    ctx.cancel.as_deref(),
                );
                match exec_res {
                    Ok(v) => {
                        if v.get("ok") == Some(&Value::Bool(false)) {
                            let _ = fs::remove_file(&out_path);
                            let msg = v
                                .get("error")
                                .and_then(|e| e.as_str())
                                .unwrap_or("browser screenshot failed")
                                .to_string();
                            return ToolExecutionResult::err_structured(
                                "browser_screenshot_error",
                                msg,
                                Some(v),
                            );
                        }
                        let mut media = Vec::new();
                        if let Ok(bytes) = fs::read(&out_path) {
                            media.push(MediaAttachment {
                                mime_type: "image/png".into(),
                                filename: "browser_screenshot.png".into(),
                                sha256: sha256_hex(&bytes),
                                raw_bytes_len: bytes.len(),
                                bytes_base64: B64.encode(&bytes),
                            });
                        }
                        let _ = fs::remove_file(&out_path);
                        ToolExecutionResult::ok_structured(v, "Captured browser screenshot")
                            .with_media(media)
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&out_path);
                        ToolExecutionResult::err_structured("browser_screenshot_error", e, None)
                    }
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported browser action '{other}'"),
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_browser_bridge_queue_command_aborts_immediately_on_cancel() {
        let bridge = Arc::new(NativeBrowserBridge::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            cancel_bg.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let res = bridge.queue_command_cancellable(
            json!({"action": "snapshot"}),
            Duration::from_secs(10),
            Some(&cancel),
        );
        assert!(res.is_err());
        assert!(
            res.unwrap_err().contains("cancelled"),
            "expected cancellation error"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "should abort promptly on cancel instead of waiting 10s"
        );
        assert_eq!(bridge.status()["pending_commands"], 0);
    }

    #[test]
    fn sanitize_profile_name_rejects_traversal_and_accepts_safe_names() {
        assert_eq!(sanitize_profile_name("work-profile_1").unwrap(), "work-profile_1");
        assert!(sanitize_profile_name("../evil").is_err());
        assert!(sanitize_profile_name("a/b").is_err());
        assert!(sanitize_profile_name("").is_err());
    }

    #[test]
    fn browser_schema_exposes_ref_som_upload_dialog_and_persistent_profile() {
        let spec = BrowserTool.spec();
        let props = &spec.schema.parameters["properties"];
        let actions: Vec<&str> = props["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for required_action in [
            "start",
            "navigate",
            "go_back",
            "go_forward",
            "reload",
            "snapshot",
            "click",
            "type_text",
            "upload_file",
            "handle_dialog",
            "screenshot",
        ] {
            assert!(
                actions.contains(&required_action),
                "missing browser action '{required_action}'"
            );
        }
        for field in [
            "ref",
            "x",
            "y",
            "clear",
            "submit",
            "annotate",
            "wait_until",
            "profile",
            "accept",
            "path",
        ] {
            assert!(
                props.get(field).is_some(),
                "missing browser schema param '{field}'"
            );
        }
    }

    #[test]
    fn persistent_cdp_socket_handles_multiple_commands_events_and_ping_on_single_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            // 1. Read HTTP upgrade handshake
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    return;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n";
            stream.write_all(resp.as_bytes()).unwrap();

            fn send_text(s: &mut TcpStream, txt: &str) {
                let data = txt.as_bytes();
                let mut f = vec![0x81u8];
                if data.len() < 126 {
                    f.push(data.len() as u8);
                } else {
                    f.push(126);
                    f.extend_from_slice(&(data.len() as u16).to_be_bytes());
                }
                f.extend_from_slice(data);
                let _ = s.write_all(&f);
            }

            // Send an unsolicited console event before responding to commands
            send_text(
                &mut stream,
                &json!({
                    "method": "Runtime.consoleAPICalled",
                    "params": {"type": "log", "args": [{"value": "persistent_ok"}]}
                })
                .to_string(),
            );

            // Serve incoming masked client frames until client disconnects
            loop {
                let mut hdr = [0u8; 2];
                if stream.read_exact(&mut hdr).is_err() {
                    break;
                }
                let op = hdr[0] & 0x0f;
                let masked = (hdr[1] & 0x80) != 0;
                let mut len = (hdr[1] & 0x7f) as usize;
                if len == 126 {
                    let mut ext = [0u8; 2];
                    if stream.read_exact(&mut ext).is_err() {
                        break;
                    }
                    len = u16::from_be_bytes(ext) as usize;
                }
                let mut mask = [0u8; 4];
                if masked && stream.read_exact(&mut mask).is_err() {
                    break;
                }
                let mut payload = vec![0u8; len];
                if stream.read_exact(&mut payload).is_err() {
                    break;
                }
                if masked {
                    for (i, b) in payload.iter_mut().enumerate() {
                        *b ^= mask[i & 3];
                    }
                }
                if op == 8 {
                    break;
                }
                if op != 1 {
                    continue;
                }
                let msg: Value = serde_json::from_slice(&payload).unwrap();
                let id = msg["id"].as_u64().unwrap();
                let method = msg["method"].as_str().unwrap_or("");
                let result = if method == "Runtime.evaluate" {
                    json!({"result": {"value": {"url": "https://example.test", "element_count": 1}}})
                } else {
                    json!({})
                };
                send_text(&mut stream, &json!({"id": id, "result": result}).to_string());
            }
        });

        let ws_url = format!("ws://127.0.0.1:{port}/devtools/page/test-1");
        let mut sock = CdpSocket::connect(&ws_url).expect("CdpSocket connect must succeed");
        let snap = sock.eval_value("1+1", None).unwrap();
        assert_eq!(snap["url"], "https://example.test");
        assert!(
            sock.buffers.console_entries.iter().any(|e| {
                e.get("source").and_then(|v| v.as_str()) == Some("cdp_runtime")
                    && e.get("text").and_then(|v| v.as_str()) == Some("persistent_ok")
            }),
            "persistent CdpSocket must buffer unsolicited CDP console events into dedicated console_entries"
        );
        drop(sock);
        let _ = server.join();
    }

    #[test]
    fn cdp_event_buffers_separate_console_exceptions_network_and_dialogs_with_filters_and_clear() {
        let mut bufs = CdpEventBuffers::default();

        // Console log + warn + uncaught exception
        bufs.push_event(json!({
            "method": "Runtime.consoleAPICalled",
            "params": {
                "type": "log",
                "args": [{"value": "boot"}, {"value": 42}],
                "stackTrace": {"callFrames": [{"functionName": "init", "url": "http://127.0.0.1:3000/app.js", "lineNumber": 12, "columnNumber": 4}]}
            }
        }));
        bufs.push_event(json!({
            "method": "Runtime.consoleAPICalled",
            "params": {"type": "warning", "args": [{"value": "deprecated hook"}]}
        }));
        bufs.push_event(json!({
            "method": "Runtime.exceptionThrown",
            "params": {
                "timestamp": 1234.5,
                "exceptionDetails": {
                    "text": "Uncaught TypeError",
                    "url": "http://127.0.0.1:3000/main.js",
                    "lineNumber": 99,
                    "columnNumber": 15,
                    "exception": {"description": "TypeError: Cannot read properties of null (reading 'foo')"},
                    "stackTrace": {"callFrames": [{"functionName": "render", "url": "http://127.0.0.1:3000/main.js", "lineNumber": 99, "columnNumber": 15}]}
                }
            }
        }));

        // Network correlation: request -> response -> loadingFinished, and request -> loadingFailed
        bufs.push_event(json!({
            "method": "Network.requestWillBeSent",
            "params": {
                "requestId": "req-1",
                "timestamp": 10.0,
                "type": "Fetch",
                "request": {"url": "http://127.0.0.1:3000/api/users", "method": "POST", "headers": {"Content-Type": "application/json"}}
            }
        }));
        assert_eq!(bufs.in_flight_network_count(), 1);
        bufs.push_event(json!({
            "method": "Network.responseReceived",
            "params": {
                "requestId": "req-1",
                "timestamp": 10.25,
                "type": "Fetch",
                "response": {"status": 500, "statusText": "Internal Server Error", "mimeType": "application/json", "headers": {"x-req": "1"}}
            }
        }));
        bufs.push_event(json!({
            "method": "Network.loadingFinished",
            "params": {"requestId": "req-1", "timestamp": 10.3}
        }));

        bufs.push_event(json!({
            "method": "Network.requestWillBeSent",
            "params": {
                "requestId": "req-2",
                "timestamp": 11.0,
                "type": "XHR",
                "request": {"url": "http://127.0.0.1:3000/api/fail", "method": "GET", "headers": {}}
            }
        }));
        bufs.push_event(json!({
            "method": "Network.loadingFailed",
            "params": {"requestId": "req-2", "timestamp": 11.1, "type": "XHR", "errorText": "net::ERR_CONNECTION_REFUSED"}
        }));
        assert_eq!(bufs.in_flight_network_count(), 0);

        // Dialog event
        bufs.push_event(json!({
            "method": "Page.javascriptDialogOpening",
            "params": {"type": "confirm", "message": "Delete item?", "defaultPrompt": "", "url": "http://127.0.0.1:3000/"}
        }));

        // Verify domain isolation: none of console/network/dialog leaked into general events
        assert!(bufs.events.is_empty());
        assert_eq!(bufs.dialogs.len(), 1);
        assert_eq!(bufs.dialogs[0]["message"], "Delete item?");

        // Query console by level="exception" and substring
        let (excs, total_c) = bufs.query_console(Some("exception"), Some("Cannot read"), 10, false);
        assert_eq!(total_c, 3);
        assert_eq!(excs.len(), 1);
        assert_eq!(excs[0]["level"], "exception");
        assert_eq!(excs[0]["line"], 99);

        // Query console by level="warn" (normalized from Chrome's "warning")
        let (warns, _) = bufs.query_console(Some("warn"), None, 10, false);
        assert_eq!(warns.len(), 1);
        assert_eq!(warns[0]["text"], "deprecated hook");

        // Clear console
        let (all_c, _) = bufs.query_console(None, None, 10, true);
        assert_eq!(all_c.len(), 3);
        assert!(bufs.console_entries.is_empty());

        // Query network: failed_only should match both 500 and net::ERR_CONNECTION_REFUSED
        let (failed, total_n) = bufs.query_network(true, None, None, None, None, 10, false);
        assert_eq!(total_n, 2);
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0]["request_id"], "req-1");
        assert_eq!(failed[0]["status"], 500);
        assert_eq!(failed[0]["method"], "POST");
        assert_eq!(failed[1]["request_id"], "req-2");
        assert_eq!(failed[1]["failed"], true);
        assert_eq!(failed[1]["error_text"], "net::ERR_CONNECTION_REFUSED");

        // Filter network by min_status + method + clear
        let (post_500, _) =
            bufs.query_network(false, Some(500), Some("/api/users"), Some("post"), Some("fetch"), 10, true);
        assert_eq!(post_500.len(), 1);
        assert!(bufs.network_entries.is_empty());
    }

    #[test]
    fn press_key_table_and_modifier_bitmask_parsing() {
        let enter = resolve_key_spec("Enter", None).unwrap();
        assert_eq!(enter.code, "Enter");
        assert_eq!(enter.vk, 13);
        assert_eq!(enter.text.as_deref(), Some("\r"));
        assert_eq!(enter.modifiers, 0);

        let cmd_a = resolve_key_spec("Cmd+a", None).unwrap();
        assert_eq!(cmd_a.key, "a");
        assert_eq!(cmd_a.code, "KeyA");
        assert_eq!(cmd_a.vk, b'A' as i64);
        assert_eq!(cmd_a.modifiers, 4);
        assert_eq!(cmd_a.text, None);

        let chord = resolve_key_spec("Ctrl+Shift+K", None).unwrap();
        assert_eq!(chord.code, "KeyK");
        assert_eq!(chord.modifiers, 2 | 8);

        let explicit_mods = resolve_key_spec("ArrowDown", Some(&json!(["Meta", "Shift", "Alt"]))).unwrap();
        assert_eq!(explicit_mods.key, "ArrowDown");
        assert_eq!(explicit_mods.code, "ArrowDown");
        assert_eq!(explicit_mods.vk, 40);
        assert_eq!(explicit_mods.modifiers, 1 | 4 | 8);
    }

    #[test]
    fn validate_browser_url_blocks_metadata_and_unsafe_schemes_while_allowing_localhost() {
        assert!(validate_browser_url("http://127.0.0.1:3000/app", true).is_ok());
        assert!(validate_browser_url("http://127.0.0.1:3000/app", false).is_ok());
        assert!(validate_browser_url("http://localhost:5173/", false).is_ok());
        assert!(validate_browser_url("http://[::1]:8080/", false).is_ok());

        // Cloud metadata & unspecified addresses must always be blocked
        assert!(validate_browser_url("http://169.254.169.254/latest/meta-data/", true).is_err());
        assert!(validate_browser_url("http://169.254.1.2/", true).is_err());
        assert!(validate_browser_url("http://0.0.0.0:8080/", true).is_err());
        assert!(validate_browser_url("http://metadata.google.internal/computeMetadata/v1/", true).is_err());

        // Unsafe schemes must always be blocked
        assert!(validate_browser_url("javascript:alert(1)", true).is_err());
        assert!(validate_browser_url("file:///etc/passwd", true).is_err());
        assert!(validate_browser_url("data:text/html,<h1>hi</h1>", true).is_err());
    }

    #[test]
    fn browser_schema_exposes_codex_devtools_debugging_actions() {
        let spec = BrowserTool.spec();
        let props = &spec.schema.parameters["properties"];
        let actions: Vec<&str> = props["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for required_action in [
            "network_body",
            "inspect_element",
            "storage",
            "emulate",
            "new_tab",
            "close_tab",
        ] {
            assert!(
                actions.contains(&required_action),
                "missing debugging action '{required_action}'"
            );
        }
        assert!(is_idempotent_read_cdp_op("inspect_element"));
        assert!(is_idempotent_read_cdp_op("storage"));
        assert!(!is_idempotent_read_cdp_op("click"));
        assert!(!is_idempotent_read_cdp_op("type_text"));
        assert!(!is_idempotent_read_cdp_op("eval"));
        assert!(!is_idempotent_read_cdp_op("navigate"));
    }

    #[test]
    fn native_browser_bridge_enqueue_normalizes_id_command_id_and_args() {
        let bridge = NativeBrowserBridge::default();
        let id = bridge.enqueue(json!({
            "action": "navigate",
            "target": "attached",
            "url": "https://example.com"
        }));
        let queued = bridge.poll_next().expect("command must be queued");
        assert_eq!(queued["id"], id);
        assert_eq!(queued["command_id"], id);
        assert_eq!(queued["action"], "navigate");
        assert_eq!(queued["args"]["url"], "https://example.com");
        assert_eq!(queued["args"]["nola_owner_id"], "nola-default");
    }

    #[cfg(unix)]
    #[test]
    fn p1_29_terminate_browser_child_kills_process_group_grandchild() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(format!(
                "sleep 30 & echo $! > '{}'; wait",
                pid_file.display()
            ))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = cmd.spawn().unwrap();
        let mut grandchild_pid: Option<libc::pid_t> = None;
        for _ in 0..50 {
            if let Ok(s) = fs::read_to_string(&pid_file) {
                if let Ok(p) = s.trim().parse::<libc::pid_t>() {
                    grandchild_pid = Some(p);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let gpid = grandchild_pid.expect("grandchild pid should be written");
        terminate_browser_child(&mut child);

        let mut dead = false;
        for _ in 0..30 {
            if unsafe { libc::kill(gpid, 0) } != 0 {
                dead = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(dead, "browser process group grandchild {gpid} must be terminated");
    }

    #[test]
    fn p2_35_cdp_socket_rejects_fragmented_message_exceeding_cumulative_limit() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // Frame 1: FIN=0, opcode=1 (text), 60 bytes
            let p1 = b"{\"data\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
            assert_eq!(p1.len(), 60);
            s.write_all(&[0x01, p1.len() as u8]).unwrap();
            s.write_all(p1).unwrap();
            // Frame 2: FIN=1, opcode=0 (continuation), 60 bytes -> cumulative 120 > limit 100
            let p2 = b"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}";
            assert_eq!(p2.len(), 60);
            s.write_all(&[0x80, p2.len() as u8]).unwrap();
            s.write_all(p2).unwrap();
            let _ = s.flush();
        });

        let stream = TcpStream::connect(addr).unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut sock = CdpSocket {
            ws_url: "ws://127.0.0.1/test".into(),
            stream,
            rx_buf: Vec::new(),
            rx_pos: 0,
            next_id: 0,
            mask_seed: 1,
            buffers: CdpEventBuffers::default(),
            stealth_installed: false,
        };
        let err = sock
            .recv_message_with_limit(Instant::now() + Duration::from_secs(2), None, 100)
            .expect_err("cumulative fragmented message over limit must fail");
        assert!(
            err.contains("fragmented message exceeds 100 bytes"),
            "unexpected error: {err}"
        );
        let _ = server.join();
    }

    #[test]
    fn p2_35_cdp_socket_rx_pos_cursor_advances_and_compacts_at_threshold() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (_s, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        });

        let stream = TcpStream::connect(addr).unwrap();
        let total = CDP_RX_COMPACT_THRESHOLD + 32;
        let payload: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let mut sock = CdpSocket {
            ws_url: "ws://127.0.0.1/test".into(),
            stream,
            rx_buf: payload.clone(),
            rx_pos: 0,
            next_id: 0,
            mask_seed: 1,
            buffers: CdpEventBuffers::default(),
            stealth_installed: false,
        };
        let deadline = Instant::now() + Duration::from_secs(2);

        // Small 2-byte reads advance rx_pos without draining rx_buf
        let first = sock.recv_exact(2, deadline, None).unwrap();
        assert_eq!(first, payload[0..2]);
        assert_eq!(sock.rx_pos, 2);
        assert_eq!(sock.rx_buf.len(), total);

        // Reading up to CDP_RX_COMPACT_THRESHOLD triggers compaction and resets rx_pos to 0
        let bulk = sock
            .recv_exact(CDP_RX_COMPACT_THRESHOLD - 2, deadline, None)
            .unwrap();
        assert_eq!(bulk, payload[2..CDP_RX_COMPACT_THRESHOLD]);
        assert_eq!(sock.rx_pos, 0);
        assert_eq!(sock.rx_buf.len(), 32);

        // Consuming remaining bytes clears rx_buf and keeps rx_pos at 0
        let tail = sock.recv_exact(32, deadline, None).unwrap();
        assert_eq!(tail, payload[CDP_RX_COMPACT_THRESHOLD..]);
        assert_eq!(sock.rx_pos, 0);
        assert!(sock.rx_buf.is_empty());

        let _ = server.join();
    }
}
