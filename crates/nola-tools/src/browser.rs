// SPDX-License-Identifier: AGPL-3.0-only
//! Managed Browser Automation (`browser` tool) & Chrome Native Bridge queue:
//! persistent native Rust RFC 6455 WebSocket CDP client, Shadow DOM/iframe ref scanner,
//! optional Set-of-Mark overlay, real CDP input events, named profiles, URL/SSRF guards,
//! and cooperative cancellation across managed CDP and attached Chrome extension bridge.

use std::collections::{BTreeMap, VecDeque};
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
const MAX_NETWORK_BODY_BYTES: usize = 16 * 1024;
const MAX_CDP_MSG_BYTES: usize = 64 * 1024 * 1024;
const CDP_RX_COMPACT_THRESHOLD: usize = 65_536;
const DEFAULT_CDP_OP_TIMEOUT: Duration = Duration::from_secs(20);

fn push_capped<T>(q: &mut VecDeque<T>, item: T, cap: usize) {
    while q.len() >= cap { q.pop_front(); }
    q.push_back(item);
}
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}
fn str_or<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(default)
}
fn trimmed_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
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
fn f64_or(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(default)
}
fn json_str_lit(opt: Option<&str>) -> String {
    serde_json::to_string(&opt).unwrap_or_else(|_| "null".into())
}
fn shared_loopback_http_client() -> Result<&'static Client, String> {
    static CLIENT: std::sync::OnceLock<Result<Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| Client::builder().no_proxy().build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}
fn png_attachment(filename: &str, bytes: &[u8], pre_b64: Option<&str>) -> MediaAttachment {
    MediaAttachment {
        mime_type: "image/png".into(),
        filename: filename.into(),
        sha256: sha256_hex(bytes),
        raw_bytes_len: bytes.len(),
        document: None,
        bytes_base64: pre_b64.map(ToString::to_string).unwrap_or_else(|| B64.encode(bytes)),
    }
}

pub(crate) fn is_sensitive_env_key(key: &str) -> bool {
    let u = key.to_ascii_uppercase();
    u.ends_with("_API_KEY") || u.ends_with("_TOKEN") || u.ends_with("_SECRET")
        || u.starts_with("ANTHROPIC_") || u.starts_with("OPENAI_") || u.starts_with("AWS_")
}

/// Only pass Chromium `--no-sandbox` as root, inside `/.dockerenv`, or with `NOLA_BROWSER_NO_SANDBOX=1`.
pub(crate) fn should_pass_no_sandbox() -> bool {
    if std::env::var("NOLA_BROWSER_NO_SANDBOX").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")) {
        return true;
    }
    if Path::new("/.dockerenv").exists() { return true; }
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 { return true; }
    false
}

fn scrub_sensitive_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if let Some(s) = k.to_str().filter(|s| is_sensitive_env_key(s)) {
            cmd.env_remove(s);
        }
    }
}

/// Sanitize a persistent profile name to safe `[a-zA-Z0-9_-]{1,64}`.
pub(crate) fn sanitize_profile_name(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 64 {
        return Err("browser profile name must be 1..=64 ASCII alphanumeric/'-'/'_' chars".into());
    }
    if !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("browser profile name may only contain ASCII letters, digits, '-' or '_'".into());
    }
    Ok(t.to_string())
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
                    _ => map.iter()
                        .filter(|(k, _)| !matches!(k.as_str(), "id" | "command_id" | "action" | "target" | "args"))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                };
                if !args_obj.get("nola_owner_id").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
                    let owner = map.get("nola_owner_id").and_then(Value::as_str).map(str::trim)
                        .filter(|s| !s.is_empty()).unwrap_or("nola-default").to_string();
                    args_obj.insert("nola_owner_id".into(), Value::String(owner));
                }
                map.insert("args".into(), Value::Object(args_obj));
                Value::Object(map)
            }
            other => json!({"id": id, "command_id": id, "args": {"nola_owner_id": "nola-default"}, "payload": other}),
        };
        push_capped(&mut self.pending.lock().unwrap(), envelope, MAX_BRIDGE_ITEMS);
        id
    }

    pub fn queue_command(&self, command: Value, timeout: Duration) -> Result<Value, String> {
        self.queue_command_cancellable(command, timeout, None)
    }

    pub fn queue_command_cancellable(&self, command: Value, timeout: Duration, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        if is_cancelled(cancel) { return Err("attached browser bridge cancelled".into()); }
        let id = self.enqueue(command);
        let deadline = Instant::now() + timeout;
        let remove_pending = || self.pending.lock().unwrap().retain(|item| str_or(item, "command_id", "") != id);
        loop {
            if let Some(res) = self.take_result(&id) { return Ok(res); }
            if is_cancelled(cancel) {
                remove_pending();
                return Err(format!("attached browser bridge cancelled while waiting for command {id}"));
            }
            if Instant::now() >= deadline {
                remove_pending();
                if !self.is_locally_connected() {
                    return Err(attached_bridge_unavailable_error(Some("Chrome extension bridge did not poll within timeout")));
                }
                return Err(format!("attached browser bridge timed out after {}ms waiting for command {id}", timeout.as_millis()));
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
        if let Some(pos) = r.iter().position(|(k, _)| k == &command_id) { r.remove(pos); }
        push_capped(&mut r, (command_id, result), MAX_BRIDGE_ITEMS);
    }

    pub fn take_result(&self, command_id: &str) -> Option<Value> {
        let mut r = self.results.lock().unwrap();
        r.iter().position(|(k, _)| k == command_id).and_then(|pos| r.remove(pos)).map(|(_, v)| v)
    }

    pub fn is_locally_connected(&self) -> bool {
        self.last_host_poll_ms.lock().unwrap().is_some_and(|t| nola_types::now_ms().saturating_sub(t) < 30_000)
    }

    pub fn status(&self) -> Value {
        let last = *self.last_host_poll_ms.lock().unwrap();
        let connected = last.is_some_and(|t| nola_types::now_ms().saturating_sub(t) < 30_000);
        json!({"connected": connected, "pending_commands": self.pending.lock().unwrap().len(), "last_poll_ms": last})
    }
}

fn remote_native_browser_config() -> Option<(String, Option<String>)> {
    let base = std::env::var("NOLA_NATIVE_BROWSER_SERVER_URL").ok()?.trim().trim_end_matches('/').to_string();
    if base.is_empty() { return None; }
    let token = std::env::var("NOLA_NATIVE_BROWSER_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    Some((base, token))
}

fn attached_bridge_unavailable_error(detail: Option<&str>) -> String {
    let prefix = detail.map(str::trim).filter(|s| !s.is_empty())
        .map(|d| format!("Attached Chrome browser bridge is not connected ({d}). "))
        .unwrap_or_else(|| "Attached Chrome browser bridge is not connected. ".to_string());
    format!(
        "{prefix}STOP and guide the user in their own language (zh-Hans / zh-Hant / en / ja / ko / de / es / fr / ru / pt-BR / ar / it / hi / id) to complete setup: \
        (1) if Google Chrome is not installed, provide the official Chrome download link (https://www.google.com/chrome/); \
        (2) if Chrome is installed, provide the Chrome Web Store link for 'Nola Native Browser Bridge' \
        (https://chromewebstore.google.com/detail/nola-native-browser-bridge/jehlokkgfkkahdepoanebeonapkdbbic) \
        and instruct them to install or enable it in Chrome (it connects automatically once enabled — no extra setup in Nola Settings is required) and reply to continue. \
        Localized quick titles — zh-Hans: 请先在 Chrome 安装或启用 Nola Native Browser Bridge 扩展；zh-Hant: 請先在 Chrome 安裝或啟用 Nola Native Browser Bridge 擴充功能；\
        en: Install or enable Nola Native Browser Bridge in Chrome; ja: Chrome で Nola Native Browser Bridge 拡張機能をインストールまたは有効化してください；\
        ko: Chrome에서 Nola Native Browser Bridge 확장 프로그램을 설치하거나 활성화해 주세요；de: Bitte Nola Native Browser Bridge in Chrome installieren oder aktivieren；\
        es: Instala o activa Nola Native Browser Bridge en Chrome；fr: Installez ou activez Nola Native Browser Bridge dans Chrome；\
        ru: Установите или включите расширение Nola Native Browser Bridge в Chrome；\
        pt-BR: Instale ou ative a extensão Nola Native Browser Bridge no Chrome；\
        ar: ثبّت أو فعّل إضافة Nola Native Browser Bridge في Chrome؛\
        it: Installa o attiva l'estensione Nola Native Browser Bridge in Chrome；\
        hi: Chrome में Nola Native Browser Bridge एक्सटेंशन इंस्टॉल या सक्षम करें；\
        id: Pasang atau aktifkan ekstensi Nola Native Browser Bridge di Chrome. \
        Do NOT silently fall back to browser(target=\"managed\") (isolated unauthenticated Chromium) or the 'computer' tool \
        when target=\"attached\" was requested; only use target=\"managed\" if the user explicitly asks to browse without their Chrome login."
    )
}

fn query_remote_native_browser_status(base_url: &str, token: Option<&str>) -> Result<Value, String> {
    let client = shared_loopback_http_client()?;
    let mut req = client.get(format!("{base_url}/api/native-browser/status")).timeout(Duration::from_secs(3));
    if let Some(tok) = token { req = req.header("X-Nola-Native-Browser-Token", tok); }
    let resp = req.send().map_err(|e| format!("failed to reach native browser server: {e}"))?;
    let status = resp.status();
    let body: Value = resp.json().map_err(|e| format!("invalid native browser status response ({status}): {e}"))?;
    if !status.is_success() {
        return Err(format!("{} (HTTP {})", str_or(&body, "error", "native browser status request failed"), status.as_u16()));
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
    if is_cancelled(cancel) { return Err("attached browser bridge cancelled".into()); }
    let args_obj: serde_json::Map<String, Value> = cmd.as_object().into_iter().flatten()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "command_id" | "action" | "target" | "args"))
        .map(|(k, v)| (k.clone(), v.clone())).collect();
    let timeout_secs = timeout.as_secs().clamp(1, 30);
    let client = shared_loopback_http_client()?;
    let mut req = client.post(format!("{base_url}/api/native-browser/command"))
        .timeout(Duration::from_secs(timeout_secs.saturating_add(5)))
        .json(&json!({"action": operation, "args": Value::Object(args_obj), "timeout_sec": timeout_secs}));
    if let Some(tok) = token { req = req.header("X-Nola-Native-Browser-Token", tok); }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(req.send()); });
    let resp = loop {
        if is_cancelled(cancel) { return Err("attached browser bridge cancelled".into()); }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(resp)) => break resp,
            Ok(Err(e)) => return Err(attached_bridge_unavailable_error(Some(&e.to_string()))),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(attached_bridge_unavailable_error(Some("remote browser request worker terminated")));
            }
        }
    };
    let status = resp.status();
    let body: Value = resp.json().map_err(|e| format!("invalid native browser command response ({status}): {e}"))?;
    if status.as_u16() == 503 || body.get("code").and_then(Value::as_str) == Some("chrome_extension_not_connected") {
        return Err(attached_bridge_unavailable_error(body.get("error").and_then(Value::as_str)));
    }
    if !status.is_success() {
        return Err(format!("{} (HTTP {})", str_or(&body, "error", "native browser command failed"), status.as_u16()));
    }
    Ok(body)
}

// ============================================================================
// Per-Domain CDP Event Ring Buffers (Console/Exceptions, Network, Dialogs)
// ============================================================================

#[derive(Debug, Clone)]
struct NetworkRecord {
    request_id: String, url: String, method: String, resource_type: String,
    status: Option<u16>, status_text: Option<String>, failed: bool, error_text: Option<String>,
    started_ts: f64, duration_ms: Option<f64>, mime_type: Option<String>,
    request_headers: Value, response_headers: Value, finished: bool,
}

fn redact_and_cap_headers(headers: &Value) -> Value {
    let Some(obj) = headers.as_object() else { return json!({}); };
    let mut out = serde_json::Map::new();
    for (k, v) in obj.iter().take(24) {
        let lower = k.to_ascii_lowercase();
        let redacted = matches!(
            lower.as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key" | "x-auth-token"
        ) || lower.contains("token") || lower.contains("secret") || lower.contains("cookie");
        if redacted {
            out.insert(k.clone(), json!("[redacted]"));
        } else if let Some(s) = v.as_str() {
            let (slice, trunc) = truncate_utf8_bytes(s, 120);
            out.insert(k.clone(), json!(if trunc { format!("{slice}...") } else { slice.to_string() }));
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

impl NetworkRecord {
    fn new(request_id: String, url: String, method: String, resource_type: String, started_ts: f64) -> Self {
        Self {
            request_id, url, method, resource_type, status: None, status_text: None, failed: false,
            error_text: None, started_ts, duration_ms: None, mime_type: None,
            request_headers: json!({}), response_headers: json!({}), finished: false,
        }
    }
    fn to_json(&self, include_headers: bool) -> Value {
        let (url_slice, url_trunc) = truncate_utf8_bytes(&self.url, 256);
        let url_out = if url_trunc { format!("{url_slice}...") } else { url_slice.to_string() };
        let mut map = serde_json::Map::new();
        map.insert("request_id".into(), json!(self.request_id));
        map.insert("url".into(), json!(url_out));
        map.insert("method".into(), json!(self.method));
        map.insert("resource_type".into(), json!(self.resource_type));
        if let Some(s) = self.status { map.insert("status".into(), json!(s)); }
        if let Some(ref st) = self.status_text { if !st.is_empty() { map.insert("status_text".into(), json!(st)); } }
        if self.failed { map.insert("failed".into(), json!(true)); }
        if let Some(ref err) = self.error_text { map.insert("error_text".into(), json!(err)); }
        if let Some(d) = self.duration_ms { map.insert("duration_ms".into(), json!((d * 100.0).round() / 100.0)); }
        if let Some(ref mt) = self.mime_type { if !mt.is_empty() { map.insert("mime_type".into(), json!(mt)); } }
        map.insert("finished".into(), json!(self.finished));
        if include_headers {
            map.insert("request_headers".into(), redact_and_cap_headers(&self.request_headers));
            map.insert("response_headers".into(), redact_and_cap_headers(&self.response_headers));
        }
        Value::Object(map)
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
        return match val { Value::String(s) => s.clone(), other => other.to_string() };
    }
    if let Some(props) = arg.pointer("/preview/properties").and_then(Value::as_array) {
        let parts: Vec<String> = props.iter().take(16).map(|p| {
            let k = str_or(p, "name", "");
            let v = p.get("value").and_then(Value::as_str).or_else(|| p.get("type").and_then(Value::as_str)).unwrap_or("");
            format!("{k}: {v}")
        }).collect();
        if !parts.is_empty() {
            let desc = arg.pointer("/preview/description").and_then(Value::as_str).unwrap_or("");
            return if desc.is_empty() || desc == "Object" { format!("{{{}}}", parts.join(", ")) } else { format!("{desc} {{{}}}", parts.join(", ")) };
        }
    }
    arg.get("description").or_else(|| arg.get("unserializableValue")).or_else(|| arg.get("type"))
        .and_then(Value::as_str).unwrap_or("").to_string()
}

fn format_cdp_stack_frames(stack_trace: Option<&Value>) -> (String, Option<i64>, Option<i64>, Vec<Value>) {
    let Some(frames) = stack_trace.and_then(|st| st.get("callFrames")).and_then(Value::as_array) else {
        return (String::new(), None, None, Vec::new());
    };
    let (mut url, mut line, mut col, mut out) = (String::new(), None, None, Vec::new());
    for (idx, f) in frames.iter().take(4).enumerate() {
        let f_url = str_or(f, "url", "").to_string();
        let f_line = f.get("lineNumber").and_then(Value::as_i64);
        let f_col = f.get("columnNumber").and_then(Value::as_i64);
        if idx == 0 { url = f_url.clone(); line = f_line; col = f_col; }
        out.push(json!({"function": str_or(f, "functionName", ""), "url": f_url, "line": f_line, "column": f_col}));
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
        (!req_id.is_empty()).then(|| self.network_entries.iter_mut().rev().find(|r| r.request_id == req_id))?
    }
    fn record_duration(rec: &mut NetworkRecord, ts: Option<f64>) {
        if let Some(t) = ts.filter(|_| rec.started_ts > 0.0) {
            rec.duration_ms = Some(((t - rec.started_ts) * 1000.0).max(0.0));
        }
    }
    fn query_ring<T>(ring: &mut VecDeque<T>, limit: usize, clear: bool, mut f: impl FnMut(&T) -> Option<Value>) -> (Vec<Value>, usize) {
        let total = ring.len();
        let mut matched: Vec<Value> = ring.iter().filter_map(&mut f).collect();
        if matched.len() > limit { matched = matched.split_off(matched.len() - limit); }
        if clear { ring.clear(); }
        (matched, total)
    }

    fn push_event(&mut self, ev: Value) {
        let method = str_or(&ev, "method", "");
        let p = ev.get("params").unwrap_or(&Value::Null);
        match method {
            "Runtime.consoleAPICalled" => {
                let args_txt = p.get("args").and_then(Value::as_array)
                    .map(|arr| arr.iter().map(format_cdp_remote_arg).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                let (url, line, column, stack) = format_cdp_stack_frames(p.get("stackTrace"));
                push_capped(&mut self.console_entries, json!({
                    "source": "cdp_runtime", "level": normalize_console_level(str_or(p, "type", "log")),
                    "text": args_txt.chars().take(400).collect::<String>(),
                    "url": url, "line": line, "column": column, "stack": stack, "timestamp": p.get("timestamp")
                }), MAX_CONSOLE_ENTRIES);
            }
            "Log.entryAdded" => if let Some(ent) = p.get("entry") {
                let (s_url, s_line, s_col, stack) = format_cdp_stack_frames(ent.get("stackTrace"));
                push_capped(&mut self.console_entries, json!({
                    "source": "cdp_log", "level": normalize_console_level(str_or(ent, "level", "info")),
                    "text": str_or(ent, "text", "").chars().take(400).collect::<String>(),
                    "url": trimmed_str(ent, "url").map(ToString::to_string).unwrap_or(s_url),
                    "line": ent.get("lineNumber").and_then(Value::as_i64).or(s_line),
                    "column": s_col, "stack": stack, "timestamp": ent.get("timestamp")
                }), MAX_CONSOLE_ENTRIES);
            },
            "Runtime.exceptionThrown" => {
                let details = p.get("exceptionDetails").unwrap_or(&Value::Null);
                let (s_url, s_line, s_col, stack) = format_cdp_stack_frames(details.get("stackTrace"));
                let text = str_or(details, "text", "Uncaught exception");
                let desc = details.pointer("/exception/description").and_then(Value::as_str)
                    .or_else(|| details.pointer("/exception/value").and_then(Value::as_str)).unwrap_or(text);
                push_capped(&mut self.console_entries, json!({
                    "source": "cdp_exception", "level": "exception",
                    "text": text.chars().take(400).collect::<String>(),
                    "description": desc.chars().take(500).collect::<String>(),
                    "url": trimmed_str(details, "url").map(ToString::to_string).unwrap_or(s_url),
                    "line": details.get("lineNumber").and_then(Value::as_i64).or(s_line),
                    "column": details.get("columnNumber").and_then(Value::as_i64).or(s_col),
                    "stack": stack, "timestamp": p.get("timestamp")
                }), MAX_CONSOLE_ENTRIES);
            }
            "Network.requestWillBeSent" => {
                let req_id = str_or(p, "requestId", "").to_string();
                let rq = p.get("request").unwrap_or(&Value::Null);
                let (url, m, rtype) = (str_or(rq, "url", "").to_string(), str_or(rq, "method", "GET").to_string(), str_or(p, "type", "Other").to_string());
                let req_headers = rq.get("headers").cloned().unwrap_or_else(|| json!({}));
                if let Some(existing) = self.find_network_mut(&req_id) {
                    existing.url = url;
                    existing.method = m;
                    if !rtype.is_empty() { existing.resource_type = rtype; }
                    existing.request_headers = req_headers;
                } else {
                    let mut rec = NetworkRecord::new(req_id, url, m, rtype, f64_or(p, "timestamp", 0.0));
                    rec.request_headers = req_headers;
                    push_capped(&mut self.network_entries, rec, MAX_NETWORK_ENTRIES);
                }
            }
            "Network.responseReceived" => {
                let req_id = str_or(p, "requestId", "");
                let rs = p.get("response").unwrap_or(&Value::Null);
                let status = rs.get("status").and_then(Value::as_u64).map(|s| s.min(u16::MAX as u64) as u16);
                let status_text = rs.get("statusText").and_then(Value::as_str).map(ToString::to_string);
                let mime_type = rs.get("mimeType").and_then(Value::as_str).map(ToString::to_string);
                let resp_headers = rs.get("headers").cloned().unwrap_or_else(|| json!({}));
                let rtype = str_or(p, "type", "").to_string();
                let ts = p.get("timestamp").and_then(Value::as_f64);
                if let Some(rec) = self.find_network_mut(req_id) {
                    rec.status = status; rec.status_text = status_text; rec.mime_type = mime_type; rec.response_headers = resp_headers;
                    if !rtype.is_empty() { rec.resource_type = rtype; }
                    Self::record_duration(rec, ts);
                } else {
                    let mut rec = NetworkRecord::new(req_id.to_string(), str_or(rs, "url", "").to_string(), String::new(),
                        if rtype.is_empty() { "Other".into() } else { rtype }, ts.unwrap_or(0.0));
                    rec.status = status; rec.status_text = status_text; rec.mime_type = mime_type; rec.response_headers = resp_headers;
                    push_capped(&mut self.network_entries, rec, MAX_NETWORK_ENTRIES);
                }
            }
            "Network.loadingFinished" => {
                let ts = p.get("timestamp").and_then(Value::as_f64);
                if let Some(rec) = self.find_network_mut(str_or(p, "requestId", "")) {
                    rec.finished = true;
                    Self::record_duration(rec, ts);
                }
            }
            "Network.loadingFailed" => {
                let (req_id, err_text, ts) = (str_or(p, "requestId", ""), str_or(p, "errorText", "loading failed").to_string(), p.get("timestamp").and_then(Value::as_f64));
                if let Some(rec) = self.find_network_mut(req_id) {
                    rec.failed = true; rec.finished = true; rec.error_text = Some(err_text);
                    Self::record_duration(rec, ts);
                } else {
                    let mut rec = NetworkRecord::new(req_id.to_string(), String::new(), String::new(), str_or(p, "type", "Other").to_string(), ts.unwrap_or(0.0));
                    rec.failed = true; rec.finished = true; rec.error_text = Some(err_text);
                    push_capped(&mut self.network_entries, rec, MAX_NETWORK_ENTRIES);
                }
            }
            "Page.javascriptDialogOpening" => push_capped(&mut self.dialogs, json!({
                "type": str_or(p, "type", "alert"), "message": str_or(p, "message", ""),
                "default_prompt": str_or(p, "defaultPrompt", ""), "url": str_or(p, "url", ""),
                "timestamp_ms": nola_types::now_ms()
            }), MAX_DIALOG_ENTRIES),
            _ => push_capped(&mut self.events, ev, MAX_CDP_BUFFERED_EVENTS),
        }
    }

    fn query_console(&mut self, level: Option<&str>, filter: Option<&str>, limit: usize, clear: bool) -> (Vec<Value>, usize) {
        let level_norm = level.map(normalize_console_level);
        let filter_lc = filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        Self::query_ring(&mut self.console_entries, limit, clear, |entry| {
            if level_norm.as_ref().is_some_and(|w| !str_or(entry, "level", "").eq_ignore_ascii_case(w)) { return None; }
            if filter_lc.as_ref().is_some_and(|sub| !["text", "description", "url"].iter().any(|k| str_or(entry, k, "").to_ascii_lowercase().contains(sub))) { return None; }
            Some(entry.clone())
        })
    }

    fn query_network(
        &mut self, failed_only: bool, min_status: Option<u16>, url_filter: Option<&str>,
        method_filter: Option<&str>, resource_type_filter: Option<&str>, limit: usize, clear: bool,
        include_headers: bool,
    ) -> (Vec<Value>, usize) {
        let url_lc = url_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        let method_uc = method_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_uppercase);
        let rtype_lc = resource_type_filter.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        Self::query_ring(&mut self.network_entries, limit, clear, |rec| {
            if failed_only && !(rec.failed || rec.status.is_some_and(|s| s >= 400)) { return None; }
            if min_status.is_some_and(|ms| !rec.status.is_some_and(|s| s >= ms)) { return None; }
            if url_lc.as_ref().is_some_and(|sub| !rec.url.to_ascii_lowercase().contains(sub)) { return None; }
            if method_uc.as_ref().is_some_and(|m| !rec.method.eq_ignore_ascii_case(m)) { return None; }
            if rtype_lc.as_ref().is_some_and(|rt| !rec.resource_type.eq_ignore_ascii_case(rt)) { return None; }
            Some(rec.to_json(include_headers))
        })
    }

    fn in_flight_network_count(&self) -> usize {
        self.network_entries.iter().filter(|r| !r.finished && !r.failed).count()
    }
}

// ============================================================================
// Persistent Native Rust RFC 6455 CDP WebSocket Client
// ============================================================================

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
        let path_q = parsed.query().map(|q| format!("{}?{q}", parsed.path())).unwrap_or_else(|| parsed.path().to_string());

        let mut stream = TcpStream::connect((host, port)).map_err(|e| format!("CDP TCP connect to {host}:{port} failed: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let raw_key = format!("nola-{}-{}", nola_types::now_ms(), new_id());
        let ws_key = B64.encode(&raw_key.as_bytes()[..16.min(raw_key.len())]);
        let req = format!(
            "GET {path_q} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).map_err(|e| format!("CDP handshake write failed: {e}"))?;

        let (mut resp, mut chunk) = (Vec::with_capacity(512), [0u8; 2048]);
        let split_pos = loop {
            let n = stream.read(&mut chunk).map_err(|e| format!("CDP handshake read failed: {e}"))?;
            if n == 0 { return Err("CDP websocket upgrade closed prematurely".into()); }
            resp.extend_from_slice(&chunk[..n]);
            if let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n") { break pos; }
            if resp.len() > 32 * 1024 { return Err("CDP handshake response header too large".into()); }
        };
        let first_line = String::from_utf8_lossy(&resp[..split_pos]).lines().next().unwrap_or("").to_string();
        if !first_line.contains(" 101 ") { return Err(format!("CDP websocket upgrade rejected: {first_line}")); }
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));

        Ok(Self {
            ws_url: ws_url.to_string(), stream, rx_buf: resp[split_pos + 4..].to_vec(), rx_pos: 0, next_id: 0,
            mask_seed: (nola_types::now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A,
            buffers: CdpEventBuffers::default(), stealth_installed: false,
        })
    }

    fn connect(ws_url: &str) -> Result<Self, String> {
        let mut sock = Self::connect_raw(ws_url)?;
        let t = Duration::from_secs(3);
        for domain in ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"] {
            let _ = sock.send_cmd(domain, json!({}), None, t);
        }
        let _ = sock.send_cmd("Emulation.setFocusEmulationEnabled", json!({"enabled": true}), None, t);
        if !sock.stealth_installed {
            let _ = sock.send_cmd("Page.addScriptToEvaluateOnNewDocument",
                json!({"source": "try{Object.defineProperty(navigator,'webdriver',{get:()=>undefined});}catch(_){}"}), None, t);
            sock.stealth_installed = true;
        }
        Ok(sock)
    }

    fn next_mask(&mut self) -> [u8; 4] {
        let mut x = self.mask_seed | 1;
        x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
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
        frame.extend(payload.iter().enumerate().map(|(i, &b)| b ^ mask[i & 3]));
        self.stream.write_all(&frame).map_err(|e| format!("CDP ws write failed: {e}"))
    }

    fn recv_exact(&mut self, n: usize, deadline: Instant, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, String> {
        let mut tmp = [0u8; 8192];
        while self.rx_buf.len().saturating_sub(self.rx_pos) < n {
            if is_cancelled(cancel) { return Err("browser CDP operation cancelled".into()); }
            if Instant::now() >= deadline { return Err("browser CDP operation timed out".into()); }
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err("CDP websocket closed by peer".into()),
                Ok(read_n) => self.rx_buf.extend_from_slice(&tmp[..read_n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
                Err(e) => return Err(format!("CDP ws read failed: {e}")),
            }
        }
        let out = self.rx_buf[self.rx_pos..self.rx_pos + n].to_vec();
        self.rx_pos += n;
        if self.rx_pos == self.rx_buf.len() {
            self.rx_buf.clear(); self.rx_pos = 0;
        } else if self.rx_pos >= CDP_RX_COMPACT_THRESHOLD {
            self.rx_buf.drain(..self.rx_pos); self.rx_pos = 0;
        }
        Ok(out)
    }

    fn recv_message(&mut self, deadline: Instant, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let (mut fragments, mut in_text) = (Vec::new(), false);
        loop {
            let hdr = self.recv_exact(2, deadline, cancel)?;
            let (fin, op, masked) = ((hdr[0] & 0x80) != 0, hdr[0] & 0x0f, (hdr[1] & 0x80) != 0);
            let mut len = (hdr[1] & 0x7f) as usize;
            if len == 126 {
                let ext = self.recv_exact(2, deadline, cancel)?;
                len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
            } else if len == 127 {
                let ext = self.recv_exact(8, deadline, cancel)?;
                let raw_len = u64::from_be_bytes(ext.try_into().unwrap());
                if raw_len > MAX_CDP_MSG_BYTES as u64 { return Err(format!("CDP websocket frame too large ({raw_len} bytes)")); }
                len = raw_len as usize;
            }
            if len > MAX_CDP_MSG_BYTES { return Err(format!("CDP websocket frame too large ({len} bytes)")); }
            if op == 0 && in_text && fragments.len().saturating_add(len) > MAX_CDP_MSG_BYTES {
                return Err(format!("CDP websocket fragmented message exceeds {MAX_CDP_MSG_BYTES} bytes"));
            }
            let mask_key = if masked {
                let m = self.recv_exact(4, deadline, cancel)?;
                Some([m[0], m[1], m[2], m[3]])
            } else { None };
            let mut payload = self.recv_exact(len, deadline, cancel)?;
            if let Some(m) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() { *b ^= m[i & 3]; }
            }
            match op {
                9 => { let _ = self.send_frame(10, &payload); continue; }
                10 => continue,
                8 => return Err("CDP websocket closed by remote".into()),
                1 => { fragments = payload; in_text = true; }
                0 if in_text => {
                    if fragments.len().saturating_add(payload.len()) > MAX_CDP_MSG_BYTES {
                        return Err(format!("CDP websocket fragmented message exceeds {MAX_CDP_MSG_BYTES} bytes"));
                    }
                    fragments.extend_from_slice(&payload);
                }
                _ => continue,
            }
            if fin && in_text {
                return serde_json::from_str(&String::from_utf8_lossy(&fragments))
                    .map_err(|e| format!("invalid CDP JSON frame: {e}"));
            }
        }
    }

    fn send_cmd(&mut self, method: &str, params: Value, cancel: Option<&AtomicBool>, timeout: Duration) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let raw = serde_json::to_vec(&json!({"id": id, "method": method, "params": params})).map_err(|e| e.to_string())?;
        self.send_frame(1, &raw)?;
        let deadline = Instant::now() + timeout;
        loop {
            let incoming = self.recv_message(deadline, cancel)?;
            if incoming.get("id").is_none() && incoming.get("method").is_some() {
                self.buffers.push_event(incoming);
                continue;
            }
            if incoming.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = incoming.get("error") { return Err(format!("CDP {method} error: {err}")); }
                let res = incoming.get("result").cloned().unwrap_or_else(|| json!({}));
                if let Some(exc) = res.get("exceptionDetails") { return Err(format!("JS exception in {method}: {exc}")); }
                return Ok(res);
            }
        }
    }

    fn drain_events(&mut self, duration: Duration, cancel: Option<&AtomicBool>) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline && !is_cancelled(cancel) {
            match self.recv_message(deadline, cancel) {
                Ok(ev) if ev.get("id").is_none() && ev.get("method").is_some() => self.buffers.push_event(ev),
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn cdp(&mut self, method: &str, params: Value, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        self.send_cmd(method, params, cancel, DEFAULT_CDP_OP_TIMEOUT)
    }

    fn eval_value(&mut self, expression: &str, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let res = self.cdp("Runtime.evaluate", json!({"expression": expression, "returnByValue": true, "awaitPromise": true}), cancel)?;
        if let Some(exception) = res.get("exceptionDetails") {
            let message = exception.pointer("/exception/description").and_then(Value::as_str)
                .unwrap_or_else(|| str_or(exception, "text", "JavaScript evaluation failed"));
            return Err(format!("page evaluation: {}", truncate_utf8_bytes(message, 512).0));
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    fn eval_str(&mut self, expression: &str, cancel: Option<&AtomicBool>) -> String {
        self.eval_value(expression, cancel).ok().and_then(|v| v.as_str().map(ToString::to_string)).unwrap_or_default()
    }

    fn dispatch_mouse(&mut self, kind: &str, x: f64, y: f64, button: Option<&str>, buttons: i64, clicks: Option<i64>, cancel: Option<&AtomicBool>) -> Result<(), String> {
        let mut p = json!({"type": kind, "x": x, "y": y, "buttons": buttons});
        if let Some(b) = button { p["button"] = json!(b); }
        if let Some(c) = clicks { p["clickCount"] = json!(c); }
        self.cdp("Input.dispatchMouseEvent", p, cancel).map(|_| ())
    }

    fn dispatch_click(&mut self, x: f64, y: f64, button: &str, click_count: i64, cancel: Option<&AtomicBool>) -> Result<(), String> {
        let mask = match button { "right" => 2, "middle" => 4, _ => 1 };
        self.dispatch_mouse("mouseMoved", x, y, None, 0, None, cancel)?;
        self.dispatch_mouse("mousePressed", x, y, Some(button), mask, Some(click_count), cancel)?;
        self.dispatch_mouse("mouseReleased", x, y, Some(button), 0, Some(click_count), cancel)
    }

    fn dispatch_key_ev(&mut self, kind: &str, key: &str, code: &str, vk: i64, modifiers: Option<i64>, text: Option<&str>, cancel: Option<&AtomicBool>) -> Result<(), String> {
        let mut p = json!({"type": kind, "key": key, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk});
        if let Some(m) = modifiers { p["modifiers"] = json!(m); }
        if let Some(t) = text { p["text"] = json!(t); p["unmodifiedText"] = json!(t); }
        self.cdp("Input.dispatchKeyEvent", p, cancel).map(|_| ())
    }

    fn dispatch_key(&mut self, spec: &KeySpec, cancel: Option<&AtomicBool>) -> Result<(), String> {
        self.dispatch_key_ev("keyDown", &spec.key, &spec.code, spec.vk, Some(spec.modifiers), spec.text.as_deref(), cancel)?;
        self.dispatch_key_ev("keyUp", &spec.key, &spec.code, spec.vk, Some(spec.modifiers), None, cancel)
    }

    fn dispatch_terminal_text(&mut self, text: &str, cancel: Option<&AtomicBool>) -> Result<(), String> {
        let mut chars = text.chars().peekable();
        let mut non_ascii = String::new();
        let flush = |sock: &mut CdpSocket, buf: &mut String| -> Result<(), String> {
            if !buf.is_empty() {
                sock.cdp("Input.insertText", json!({"text": buf.as_str()}), cancel)?;
                buf.clear();
            }
            Ok(())
        };
        while let Some(ch) = chars.next() {
            if ch == '\r' || ch == '\n' {
                flush(self, &mut non_ascii)?;
                if ch == '\r' && chars.peek() == Some(&'\n') { chars.next(); }
                self.dispatch_key(&resolve_key_spec("Enter", None)?, cancel)?;
            } else if ch == '\t' {
                flush(self, &mut non_ascii)?;
                self.dispatch_key(&resolve_key_spec("Tab", None)?, cancel)?;
            } else if ch.is_ascii() && !ch.is_ascii_control() {
                flush(self, &mut non_ascii)?;
                let (code, vk) = ascii_key_code(ch);
                let ks = ch.to_string();
                self.dispatch_key_ev("rawKeyDown", &ks, &code, vk, None, None, cancel)?;
                self.dispatch_key_ev("char", &ks, &code, vk, None, Some(&ks), cancel)?;
                self.dispatch_key_ev("keyUp", &ks, &code, vk, None, None, cancel)?;
            } else {
                non_ascii.push(ch);
            }
        }
        flush(self, &mut non_ascii)
    }

    /// Resolve element center coordinates; retries only selector preflight (never stale refs).
    fn resolve_center(&mut self, ref_id: Option<&str>, selector: Option<&str>, cancel: Option<&AtomicBool>) -> Result<Result<Value, Value>, String> {
        let script = resolve_center_js(ref_id, selector);
        let deadline = Instant::now() + Duration::from_millis(1200);
        loop {
            let info = self.eval_value(&script, cancel)?;
            if info.get("ok") == Some(&Value::Bool(true)) { return Ok(Ok(info)); }
            if Instant::now() >= deadline || ref_id.is_some() || selector.is_none() { return Ok(Err(info)); }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

fn ascii_key_code(ch: char) -> (String, i64) {
    if ch == ' ' { ("Space".into(), 32) }
    else if ch.is_ascii_alphabetic() { let u = ch.to_ascii_uppercase(); (format!("Key{u}"), u as i64) }
    else if ch.is_ascii_digit() { (format!("Digit{ch}"), ch as i64) }
    else { (String::new(), 0) }
}

// ============================================================================
// JS Helpers: Ref ID Scanner (Shadow DOM + Same-Origin iframe) & SoM Overlay
// ============================================================================

fn snapshot_script() -> String {
    static NEXT_REF: AtomicU64 = AtomicU64::new(1);
    let base = NEXT_REF.fetch_add(150, Ordering::Relaxed);
    SNAPSHOT_AND_INDEX_JS.replace("__REF_BASE__", &base.to_string())
}

const SCROLL_JS: &str = include_str!("../../../apps/web/native_browser/extension/scroll.js");
const SNAPSHOT_AND_INDEX_JS: &str = concat!(
    "(() => {\n",
    include_str!("../../../apps/web/native_browser/extension/page-state.js"),
    r#"
const MAX_REFS=80,refs=Object.create(null),ids=window.__nolaNodeIds??=new WeakMap(),elements=[],encoder=new TextEncoder();
let nextRef=__REF_BASE__,counter=0,available=13400,truncated=false,viewportPass=true;
function isInteractive(el){
  if(!el||el.nodeType!==1)return false;
  const tag=el.tagName.toLowerCase();
  if(['a','button','input','textarea','select','summary','option'].includes(tag)||el.isContentEditable)return true;
  const role=(el.getAttribute('role')||'').toLowerCase();
  if(['button','link','textbox','searchbox','checkbox','radio','switch','combobox','listbox','option','tab','menuitem','slider','spinbutton','application'].includes(role))return true;
  if(el.classList&&(el.classList.contains('xterm')||el.classList.contains('xterm-screen')))return true;
  if(tag==='canvas'){const cr=el.getBoundingClientRect();if(cr.width>=120&&cr.height>=60)return true;}
  return el.hasAttribute('onclick')||(el.hasAttribute('tabindex')&&el.getAttribute('tabindex')!=='-1');
}
function isVisible(el,r){
  if(!r||(r.width<2&&r.height<2))return false;
  const cs=(el.ownerDocument?.defaultView||window).getComputedStyle(el);
  return !(!cs||cs.display==='none'||cs.visibility==='hidden'||parseFloat(cs.opacity||'1')===0);
}
function labelFor(el){
  const aria=el.getAttribute('aria-label')||el.getAttribute('title')||el.getAttribute('placeholder');
  if(aria&&aria.trim())return aria.trim().slice(0,80);
  if(el.id&&el.ownerDocument){try{const l=el.ownerDocument.querySelector(`label[for="${CSS.escape(el.id)}"]`);if(l&&l.innerText&&l.innerText.trim())return l.innerText.trim().slice(0,80);}catch(_){}}
  if(el.type==='password')return '';
  return (el.innerText||el.textContent||el.value||'').replace(/\s+/g,' ').trim().slice(0,80);
}
function walk(root,fx,fy,fp){
  if(!root||counter>=MAX_REFS)return;
  for(const el of(root.querySelectorAll?root.querySelectorAll('*'):[])){
    if(counter>=MAX_REFS)break;
    if(el.id==='__nola_som_overlay')continue;
    if(isInteractive(el)){
      const r=el.getBoundingClientRect();
      const onscreen=r.bottom+fy>0&&r.top+fy<innerHeight&&r.right+fx>0&&r.left+fx<innerWidth;
      if(onscreen===viewportPass&&isVisible(el,r)){
        counter+=1;
        if(!ids.has(el))ids.set(el,'e'+nextRef++);
        const ref=ids.get(el);refs[ref]={el,frameOffsetX:fx,frameOffsetY:fy};
        const tag=el.tagName.toLowerCase();
        const item={ref,tag,role:el.getAttribute('role')||(tag==='a'?'link':tag==='button'?'button':tag),name:labelFor(el),x:Math.round(fx+r.left+r.width/2),y:Math.round(fy+r.top+r.height/2),width:Math.round(r.width),height:Math.round(r.height)};
        if(el.id)item.id=el.id.slice(0,96);
        if(tag==='a'){const href=el.getAttribute('href');if(href&&!href.startsWith('javascript:'))item.href=href.slice(0,160);}
        if(tag==='input'||tag==='textarea'||tag==='select'){
          item.type=el.type||tag;
          if(typeof el.value==='string'&&el.type!=='password')item.value=el.value.slice(0,80);
          if(el.type==='checkbox'||el.type==='radio')item.checked=!!el.checked;
        }
        if(el.isContentEditable)item.contentEditable=true;
        if(el.disabled||el.getAttribute('aria-disabled')==='true')item.disabled=true;
        if(fp)item.frame=fp.slice(0,96);
        if(!item.name)delete item.name;if(!item.value)delete item.value;if(item.role===tag)delete item.role;
        const bytes=encoder.encode(JSON.stringify(item)).length+1;
        if(bytes>available){delete refs[ref];truncated=true;counter=MAX_REFS;break;}
        available-=bytes;elements.push(item);
      }
    }
    if(el.shadowRoot)walk(el.shadowRoot,fx,fy,fp);
    if(el.tagName==='IFRAME'){try{const doc=el.contentDocument;if(doc){const fr=el.getBoundingClientRect();walk(doc,fx+fr.left+el.clientLeft,fy+fr.top+el.clientTop,(fp?fp+'>':'')+(el.id||el.name||'iframe'));}}catch(_){}}
  }
}
walk(document,0,0,'');viewportPass=false;walk(document,0,0,'');
window.__nolaRefs=refs;
const text=collectPageState(0);let excerpt=text;
while(encoder.encode(JSON.stringify(excerpt)).length>6800)excerpt=excerpt.slice(0,Math.floor(excerpt.length*0.85));
return {url:location.href.slice(0,360),title:document.title.slice(0,120),viewport:{width:window.innerWidth||0,height:window.innerHeight||0,scrollX:Math.round(window.scrollX),scrollY:Math.round(window.scrollY)},text:excerpt,truncated:truncated||counter>=MAX_REFS||excerpt.length<text.length||text.length>=4000,element_count:elements.length,elements};
})()"#
);

const FRAME_OFFSET_JS: &str = r#"function liveFrameOffset(el,fx,fy){let ox=0,oy=0,w=false;try{let win=el.ownerDocument?.defaultView;while(win&&win!==window){const fe=win.frameElement;if(!fe)break;const fr=fe.getBoundingClientRect();ox+=fr.left+fe.clientLeft;oy+=fr.top+fe.clientTop;w=true;win=win.parent;}}catch(_){}return w?{ox,oy}:{ox:fx||0,oy:fy||0};}"#;

fn som_show_overlay_js() -> String {
    format!(
        r#"(()=>{{const old=document.getElementById('__nola_som_overlay');if(old)old.remove();const host=document.createElement('div');host.id='__nola_som_overlay';host.style.cssText='position:fixed;inset:0;pointer-events:none;z-index:2147483647;';{FRAME_OFFSET_JS}let count=0;for(const[ref,entry]of Object.entries(window.__nolaRefs||{{}})){{const el=entry&&entry.el?entry.el:entry;if(!el||!el.isConnected||!el.getBoundingClientRect)continue;const r=el.getBoundingClientRect(),off=liveFrameOffset(el,entry?.frameOffsetX,entry?.frameOffsetY),left=off.ox+r.left,top=off.oy+r.top;if(r.width<2||r.height<2||top+r.height<0||top>window.innerHeight||left+r.width<0||left>window.innerWidth)continue;const box=document.createElement('div');box.style.cssText=`position:fixed;left:${{left}}px;top:${{top}}px;width:${{r.width}}px;height:${{r.height}}px;border:2px solid #e11d48;border-radius:3px;box-sizing:border-box;`;const tag=document.createElement('span');tag.textContent=ref;tag.style.cssText='position:absolute;left:-2px;top:-16px;background:#e11d48;color:#fff;font:700 10px/14px monospace;padding:0 3px;border-radius:2px;';box.appendChild(tag);host.appendChild(box);count+=1;}}document.documentElement.appendChild(host);return count;}})()"#
    )
}

const SOM_HIDE_OVERLAY_JS: &str = "(()=>{const o=document.getElementById('__nola_som_overlay');if(o)o.remove();return true;})()";

fn resolve_element_with_offset_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let (rj, sj) = (json_str_lit(ref_id), json_str_lit(selector));
    format!(
        r#"(()=>{{const refId={rj},sel={sj};{FRAME_OFFSET_JS}if(refId&&window.__nolaRefs&&window.__nolaRefs[refId]){{const entry=window.__nolaRefs[refId],el=entry&&entry.el?entry.el:entry;if(el&&el.isConnected){{const off=liveFrameOffset(el,entry?.frameOffsetX,entry?.frameOffsetY);return{{el,ox:off.ox,oy:off.oy}};}}}}if(refId)return null;if(sel){{const direct=document.querySelector(sel);if(direct)return{{el:direct,ox:0,oy:0}};const stack=[{{root:document,ox:0,oy:0}}];while(stack.length){{const cur=stack.pop();for(const n of cur.root.querySelectorAll('*')){{if(n.shadowRoot){{const f=n.shadowRoot.querySelector(sel);if(f)return{{el:f,ox:cur.ox,oy:cur.oy}};stack.push({{root:n.shadowRoot,ox:cur.ox,oy:cur.oy}});}}if(n.tagName==='IFRAME'){{try{{const doc=n.contentDocument;if(doc){{const fr=n.getBoundingClientRect(),fx=cur.ox+fr.left,fy=cur.oy+fr.top,f=doc.querySelector(sel);if(f)return{{el:f,ox:fx,oy:fy}};stack.push({{root:doc,ox:fx,oy:fy}});}}}}catch(_){{}}}}}}}}}}return null;}})()"#
    )
}

fn resolve_element_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    format!("(()=>{{const h={};return h?h.el:null;}})()", resolve_element_with_offset_js(ref_id, selector))
}

fn resolve_center_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_with_offset_js(ref_id, selector);
    format!(
        r#"(()=>{{const hit={finder};if(!hit||!hit.el)return{{ok:false,error:'element not found (call snapshot first for fresh ref IDs or verify selector)'}};const e=hit.el;if(e.matches(':disabled, [aria-disabled="true"]'))return{{ok:false,error:'element disabled'}};e.scrollIntoView({{block:'center',inline:'center',behavior:'instant'}});{FRAME_OFFSET_JS}const off=liveFrameOffset(e,hit.ox,hit.oy),r=e.getBoundingClientRect(),win=e.ownerDocument.defaultView,left=Math.max(0,r.left),right=Math.min(win.innerWidth,r.right),top=Math.max(0,r.top),bottom=Math.min(win.innerHeight,r.bottom);if(right<=left||bottom<=top||win.getComputedStyle(e).opacity==='0')return{{ok:false,error:'element hidden or outside viewport'}};let node=e,px=(left+right)/2,py=(top+bottom)/2;while(node){{const root=node.getRootNode(),front=root.elementFromPoint(px,py);if(!front||(front!==node&&!node.contains(front)))return{{ok:false,error:'element covered; inspect the page before retrying'}};if(root.host){{node=root.host;continue;}}node=root.defaultView.frameElement;if(node){{const f=node.getBoundingClientRect();px+=f.left+node.clientLeft;py+=f.top+node.clientTop;}}}}return{{ok:true,x:px,y:py,left:off.ox+r.left,top:off.oy+r.top,scrollX:window.scrollX||0,scrollY:window.scrollY||0,width:r.width,height:r.height,tag:e.tagName.toLowerCase(),isContentEditable:!!e.isContentEditable}};}})()"#
    )
}

fn resolve_drag_centers_js(src_ref: Option<&str>, src_sel: Option<&str>, dst_ref: Option<&str>, dst_sel: Option<&str>) -> String {
    let (sf, df) = (resolve_element_with_offset_js(src_ref, src_sel), resolve_element_with_offset_js(dst_ref, dst_sel));
    format!(
        r#"(()=>{{const sh={sf};if(!sh||!sh.el)return{{ok:false,error:'drag source element not found (call snapshot first for fresh ref IDs or verify selector)'}};const dh={df};if(!dh||!dh.el)return{{ok:false,error:'drag target element not found (call snapshot first for fresh ref IDs or verify selector)'}};const src=sh.el,dst=dh.el;if(src.matches(':disabled, [aria-disabled="true"]'))return{{ok:false,error:'drag source element disabled'}};if(dst.matches(':disabled, [aria-disabled="true"]'))return{{ok:false,error:'drag target element disabled'}};{FRAME_OFFSET_JS}src.scrollIntoView({{block:'center',inline:'center',behavior:'instant'}});const dr=dst.getBoundingClientRect(),dw=dst.ownerDocument.defaultView;if(!(dr.width>0&&dr.height>0&&dr.left>=0&&dr.top>=0&&dr.right<=dw.innerWidth&&dr.bottom<=dw.innerHeight))dst.scrollIntoView({{block:'nearest',inline:'nearest',behavior:'instant'}});const pt=(el,h,lbl)=>{{const off=liveFrameOffset(el,h.ox,h.oy),r=el.getBoundingClientRect(),w=el.ownerDocument.defaultView,l=Math.max(0,r.left),ri=Math.min(w.innerWidth,r.right),t=Math.max(0,r.top),b=Math.min(w.innerHeight,r.bottom);if(ri<=l||b<=t||w.getComputedStyle(el).opacity==='0')return{{ok:false,error:`${{lbl}} element hidden or outside viewport`}};return{{ok:true,x:off.ox+(l+ri)/2,y:off.oy+(t+b)/2}};}};const p1=pt(src,sh,'drag source');if(!p1.ok)return p1;const p2=pt(dst,dh,'drag target');if(!p2.ok)return p2;return{{ok:true,x1:p1.x,y1:p1.y,x2:p2.x,y2:p2.y}};}})()"#
    )
}

fn inspect_element_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_with_offset_js(ref_id, selector);
    format!(
        r#"(()=>{{const hit={finder};if(!hit||!hit.el)return{{ok:false,error:'element not found (call snapshot first for fresh ref IDs or verify selector)'}};const e=hit.el,r=e.getBoundingClientRect(),cs=(e.ownerDocument?.defaultView||window).getComputedStyle(e),attrs={{}};for(const a of Array.from(e.attributes||[]))attrs[a.name]=String(a.value).slice(0,500);const rawHtml=String(e.outerHTML||''),truncated=rawHtml.length>4096,tag=e.tagName.toLowerCase(),rd=v=>Math.round(v*100)/100;let val=null;if('value'in e&&e.value!==undefined)val=(tag==='input'&&e.type==='password')?'[redacted]':String(e.value).slice(0,1000);return{{ok:true,tag,id:e.id||'',classes:Array.from(e.classList||[]),attributes:attrs,rect:{{x:rd(hit.ox+r.left),y:rd(hit.oy+r.top),left:rd(hit.ox+r.left),top:rd(hit.oy+r.top),right:rd(hit.ox+r.right),bottom:rd(hit.oy+r.bottom),width:rd(r.width),height:rd(r.height)}},computed_style:{{display:cs?.display||'',visibility:cs?.visibility||'',opacity:cs?.opacity||'',color:cs?.color||'',backgroundColor:cs?.backgroundColor||'',fontSize:cs?.fontSize||'',width:cs?.width||'',height:cs?.height||'',position:cs?.position||'',zIndex:cs?.zIndex||'',overflow:cs?.overflow||'',pointerEvents:cs?.pointerEvents||''}},text:(e.innerText||e.textContent||'').replace(/\s+/g,' ').trim().slice(0,2000),value:val,disabled:!!(e.disabled||e.getAttribute('aria-disabled')==='true'),checked:('checked'in e)?!!e.checked:null,outer_html:truncated?rawHtml.slice(0,4096):rawHtml,outer_html_truncated:truncated}};}})()"#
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
        self.child.as_mut().is_some_and(|ch| matches!(ch.try_wait(), Ok(None)))
    }
}

impl Drop for ManagedBrowserSession {
    fn drop(&mut self) {
        self.cdp = None;
        if let Some(mut ch) = self.child.take() { kill_process_group(&mut ch, Duration::from_millis(250)); }
        if !self.persistent_profile { let _ = fs::remove_dir_all(&self.user_data_dir); }
    }
}

#[derive(Default)]
pub struct BrowserManager {
    managed: Mutex<BTreeMap<String, Arc<ManagedBrowser>>>,
    pub native_bridge: Arc<NativeBrowserBridge>,
    remote_bridge_fallback: Mutex<Option<(String, Option<String>)>>,
}

impl BrowserManager {
    pub fn with_native_bridge(native_bridge: Arc<NativeBrowserBridge>) -> Self {
        Self {
            native_bridge,
            managed: Mutex::default(),
            remote_bridge_fallback: Mutex::default(),
        }
    }
    pub fn native_bridge(&self) -> &Arc<NativeBrowserBridge> { &self.native_bridge }

    pub fn set_remote_native_browser_fallback(&self, server_url: String, token: Option<String>) {
        let base = server_url.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            return;
        }
        let clean_tok = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if let Ok(mut guard) = self.remote_bridge_fallback.lock() {
            *guard = Some((base, clean_tok));
        }
    }

    pub(crate) fn effective_remote_native_browser_config(&self) -> Option<(String, Option<String>)> {
        remote_native_browser_config().or_else(|| {
            self.remote_bridge_fallback
                .lock()
                .ok()
                .and_then(|g| g.clone())
        })
    }

    fn for_conversation(&self, owner: &str) -> Arc<ManagedBrowser> {
        let mut sessions = self.managed.lock().unwrap();
        if let Some(b) = sessions.get(owner) { return b.clone(); }
        sessions.retain(|_, b| Arc::strong_count(b) > 1 || b.is_running());
        sessions.entry(owner.to_owned()).or_default().clone()
    }

    pub fn close_for_conversation(&self, owner: &str) {
        drop(self.managed.lock().unwrap().remove(owner));
    }

    pub fn is_running(&self) -> bool {
        let sessions: Vec<_> = self.managed.lock().unwrap().values().cloned().collect();
        sessions.iter().any(|b| b.is_running())
    }

    pub fn is_attached_connected(&self) -> bool {
        if self.native_bridge.is_locally_connected() { return true; }
        self.effective_remote_native_browser_config()
            .and_then(|(u, t)| query_remote_native_browser_status(&u, t.as_deref()).ok())
            .is_some_and(|st| st.get("connected").and_then(Value::as_bool) == Some(true))
    }

    fn status(&self, browser: &ManagedBrowser) -> Value {
        let native_status = if self.native_bridge.is_locally_connected() {
            self.native_bridge.status()
        } else if let Some((u, t)) = self.effective_remote_native_browser_config() {
            query_remote_native_browser_status(&u, t.as_deref()).unwrap_or_else(|_| self.native_bridge.status())
        } else {
            self.native_bridge.status()
        };
        match browser.live_session().as_ref() {
            Some(s) => json!({
                "running": true, "cdp_endpoint": format!("http://127.0.0.1:{}", s.cdp_port),
                "active_target_id": s.active_target_id, "persistent_profile": s.persistent_profile,
                "cdp_connected": s.cdp.is_some(), "native_bridge": native_status
            }),
            None => json!({"running": false, "native_bridge": native_status}),
        }
    }
}

#[derive(Default)]
struct ManagedBrowser {
    session: Mutex<Option<ManagedBrowserSession>>,
}

impl ManagedBrowser {
    fn live_session(&self) -> std::sync::MutexGuard<'_, Option<ManagedBrowserSession>> {
        let mut g = self.session.lock().unwrap();
        if g.as_mut().is_some_and(|s| !s.is_alive()) { *g = None; }
        g
    }

    fn is_running(&self) -> bool {
        match self.session.try_lock() {
            Ok(mut g) => { if g.as_mut().is_some_and(|s| !s.is_alive()) { *g = None; } g.is_some() }
            Err(std::sync::TryLockError::WouldBlock) => true,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().is_some(),
        }
    }

    fn start(&self, headless: bool, profile_name: Option<&str>, network_allowed: bool) -> Result<Value, String> {
        let mut g = self.live_session();
        if let Some(s) = g.as_ref() {
            return Ok(json!({
                "running": true, "cdp_endpoint": format!("http://127.0.0.1:{}", s.cdp_port),
                "active_target_id": s.active_target_id, "persistent_profile": s.persistent_profile
            }));
        }
        let bin = find_chromium_binary().ok_or_else(|| "no Chrome/Chromium binary found on PATH".to_string())?;
        let port = allocate_loopback_port()?;
        let (profile_dir, persistent_profile) = if let Some(raw_name) = profile_name {
            let base = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir).join(".nola/browser-profiles").join(sanitize_profile_name(raw_name)?);
            fs::create_dir_all(&base).map_err(|e| format!("failed to create persistent browser profile dir: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
            }
            (base, true)
        } else {
            let tmp = std::env::temp_dir().join(format!("nola-v2-browser-{port}-{}", new_id()));
            let _ = fs::create_dir_all(&tmp);
            (tmp, false)
        };

        let mut cmd = Command::new(&bin);
        scrub_sensitive_env(&mut cmd);
        cmd.args([
            &format!("--remote-debugging-port={port}"),
            "--remote-debugging-address=127.0.0.1",
            &format!("--user-data-dir={}", profile_dir.display()),
            "--no-first-run", "--no-default-browser-check", "--window-size=1280,900", "--disable-gpu",
        ]);
        if should_pass_no_sandbox() { cmd.arg("--no-sandbox"); }
        #[cfg(target_os = "macos")]
        cmd.arg("--use-mock-keychain");
        #[cfg(target_os = "linux")]
        cmd.arg("--password-store=basic");
        if headless {
            cmd.arg("--headless=new");
            // Headless browsers never show Chromium's bad_flags_prompt infobar, so enforce loopback-only DNS
            // directly when network_allowed is false.
            if !network_allowed {
                cmd.arg("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1, EXCLUDE ::1");
            }
        }
        cmd.arg("about:blank").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        configure_process_group(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            if !persistent_profile { let _ = fs::remove_dir_all(&profile_dir); }
            format!("failed to launch {bin}: {e}")
        })?;

        let client = shared_loopback_http_client()?;
        let version_url = format!("http://127.0.0.1:{port}/json/version");
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut ready = false;
        while Instant::now() < deadline {
            if client.get(&version_url).timeout(Duration::from_secs(2)).send().is_ok_and(|r| r.status().is_success()) { ready = true; break; }
            std::thread::sleep(Duration::from_millis(120));
        }
        if !ready {
            kill_process_group(&mut child, Duration::from_millis(250));
            if !persistent_profile { let _ = fs::remove_dir_all(&profile_dir); }
            return Err(format!("browser launched ({bin}) but CDP port {port} did not become ready"));
        }

        *g = Some(ManagedBrowserSession {
            child: Some(child), cdp_port: port, user_data_dir: profile_dir,
            persistent_profile, active_target_id: None, cdp: None,
        });
        Ok(json!({
            "running": true, "headless": headless, "binary": bin,
            "cdp_endpoint": format!("http://127.0.0.1:{port}"), "persistent_profile": persistent_profile
        }))
    }

    fn stop(&self) -> Value {
        let old = self.session.lock().unwrap_or_else(|e| e.into_inner()).take();
        json!({"stopped": old.is_some()})
    }

    fn cdp_port(&self) -> Result<u16, String> {
        self.live_session().as_ref().map(|s| s.cdp_port)
            .ok_or_else(|| "browser is not running; call browser with action='start' first".into())
    }

    fn active_target_id(&self) -> Option<String> {
        self.session.lock().unwrap().as_ref().and_then(|s| s.active_target_id.clone())
    }

    fn set_active_target_id(&self, target_id: Option<String>) {
        if let Some(s) = self.session.lock().unwrap().as_mut() {
            if s.active_target_id != target_id { s.cdp = None; }
            s.active_target_id = target_id;
        }
    }

    fn list_tabs(&self) -> Result<Vec<Value>, String> {
        let port = self.cdp_port()?;
        let tabs: Vec<Value> = shared_loopback_http_client()?
            .get(format!("http://127.0.0.1:{port}/json/list")).timeout(Duration::from_secs(5)).send()
            .map_err(|e| format!("cdp list failed: {e}"))?.json().map_err(|e| e.to_string())?;
        Ok(tabs.into_iter().filter(|t| t.get("type").and_then(Value::as_str) == Some("page")).collect())
    }

    fn switch_page(&self, args: &Value) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        if tabs.is_empty() { return Err("no active browser page targets".into()); }
        let found = if let Some(tid) = args.get("target_id").and_then(Value::as_str) {
            tabs.iter().enumerate().find(|(_, t)| t.get("id").and_then(Value::as_str) == Some(tid))
        } else if let Some(idx) = args.get("tab_index").or_else(|| args.get("index")).and_then(Value::as_u64) {
            tabs.get(idx as usize).map(|t| (idx as usize, t))
        } else if let Some(sub) = trimmed_str_any(args, &["url_substring", "url"]) {
            let sub_lc = sub.to_ascii_lowercase();
            let mut m = tabs.iter().enumerate().filter(|(_, t)| {
                str_or(t, "url", "").to_ascii_lowercase().contains(&sub_lc)
                    || str_or(t, "title", "").to_ascii_lowercase().contains(&sub_lc)
            });
            let first = m.next();
            if m.next().is_some() { return Err("multiple pages matched; select a target_id from tabs".into()); }
            first
        } else {
            return Err("switch_page requires 'tab_index' (or 'index'), 'url_substring' (or 'url'), or 'target_id'".into());
        };
        let Some((idx, tab)) = found else {
            return Err(format!("no matching browser page found among {} open tab(s)", tabs.len()));
        };
        let tid = tab.get("id").and_then(Value::as_str).ok_or_else(|| "selected tab missing id".to_string())?.to_string();
        let port = self.cdp_port()?;
        let _ = shared_loopback_http_client()?.get(format!("http://127.0.0.1:{port}/json/activate/{tid}")).timeout(Duration::from_secs(3)).send();
        self.set_active_target_id(Some(tid.clone()));
        Ok(json!({"ok": true, "index": idx, "target_id": tid, "url": str_or(tab, "url", ""), "title": str_or(tab, "title", "")}))
    }

    fn resolve_active_ws_url(&self) -> Result<String, String> {
        let tabs = self.list_tabs()?;
        if tabs.is_empty() { return Err("no active browser page target".into()); }
        let active_id = self.active_target_id();
        let chosen = active_id.as_deref()
            .and_then(|tid| tabs.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(tid)))
            .or_else(|| active_id.is_none().then(|| tabs.first()).flatten())
            .ok_or_else(|| "selected tab closed; list tabs and switch_page before continuing".to_string())?;
        if let Some(tid) = chosen.get("id").and_then(Value::as_str) { self.set_active_target_id(Some(tid.to_string())); }
        chosen.get("webSocketDebuggerUrl").and_then(Value::as_str).map(ToString::to_string)
            .ok_or_else(|| "selected browser tab missing webSocketDebuggerUrl".to_string())
    }

    fn with_connected_session<T>(&self, ws_url: &str, f: impl FnOnce(&mut ManagedBrowserSession) -> Result<T, String>) -> Result<T, String> {
        let mut g = self.session.lock().unwrap();
        let session = g.as_mut().ok_or_else(|| "browser is not running; call browser with action='start' first".to_string())?;
        if session.cdp.as_ref().is_none_or(|c| c.ws_url != ws_url) {
            session.cdp = Some(CdpSocket::connect(ws_url)?);
        }
        f(session)
    }

    fn browser_ws_url(&self) -> Result<String, String> {
        let port = self.cdp_port()?;
        let body: Value = shared_loopback_http_client()?
            .get(format!("http://127.0.0.1:{port}/json/version")).timeout(Duration::from_secs(3)).send()
            .map_err(|e| format!("cdp version failed: {e}"))?.json().map_err(|e| e.to_string())?;
        body.get("webSocketDebuggerUrl").and_then(Value::as_str).map(ToString::to_string)
            .ok_or_else(|| "browser /json/version missing webSocketDebuggerUrl".to_string())
    }

    fn resolve_any_page_ws_url(&self) -> Result<String, String> {
        self.resolve_active_ws_url().or_else(|_| {
            let tabs = self.list_tabs()?;
            let first = tabs.first().ok_or_else(|| "no active browser page target".to_string())?;
            if let Some(tid) = first.get("id").and_then(Value::as_str) { self.set_active_target_id(Some(tid.to_string())); }
            first.get("webSocketDebuggerUrl").and_then(Value::as_str).map(ToString::to_string)
                .ok_or_else(|| "fallback browser tab missing webSocketDebuggerUrl".to_string())
        })
    }

    fn new_tab(&self, url: &str, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let create = |sock: &mut CdpSocket| -> Result<String, String> {
            let res = sock.cdp("Target.createTarget", json!({"url": url}), cancel)?;
            let tid = res.get("targetId").and_then(Value::as_str)
                .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?.to_string();
            let _ = sock.send_cmd("Target.activateTarget", json!({"targetId": tid}), cancel, Duration::from_secs(3));
            Ok(tid)
        };
        let new_tid = if let Ok(browser_ws) = self.browser_ws_url() {
            create(&mut CdpSocket::connect_raw(&browser_ws)?)?
        } else {
            let ws_url = self.resolve_any_page_ws_url()?;
            self.with_connected_session(&ws_url, |s| {
                create(s.cdp.as_mut().unwrap()).inspect_err(|_| { s.cdp = None; })
            })?
        };
        self.set_active_target_id(Some(new_tid.clone()));
        Ok(json!({"ok": true, "target_id": new_tid, "url": url}))
    }

    fn close_tab(&self, target_id: Option<&str>, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let tabs = self.list_tabs()?;
        let active = self.active_target_id();
        let active_exists = active.as_deref().is_some_and(|aid| tabs.iter().any(|t| t.get("id").and_then(Value::as_str) == Some(aid)));
        let tid = target_id.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
            .or_else(|| active_exists.then(|| active.clone()).flatten())
            .or_else(|| tabs.first().and_then(|t| t.get("id").and_then(Value::as_str)).map(ToString::to_string))
            .ok_or_else(|| "no active browser tab to close".to_string())?;

        if let Ok(browser_ws) = self.browser_ws_url() {
            let res = CdpSocket::connect_raw(&browser_ws)?.cdp("Target.closeTarget", json!({"targetId": tid}), cancel)?;
            if res.get("success") == Some(&Value::Bool(false)) { return Err(format!("failed to close browser tab '{tid}'")); }
            if let Some(s) = self.session.lock().unwrap().as_mut() {
                if s.active_target_id.as_deref() == Some(tid.as_str()) || !active_exists {
                    s.active_target_id = None; s.cdp = None;
                }
            }
        } else {
            let ws_url = self.resolve_any_page_ws_url()?;
            self.with_connected_session(&ws_url, |s| {
                let closing_active = s.active_target_id.as_deref() == Some(tid.as_str());
                match s.cdp.as_mut().unwrap().cdp("Target.closeTarget", json!({"targetId": tid}), cancel) {
                    Ok(v) if v.get("success") == Some(&Value::Bool(false)) => return Err(format!("failed to close browser tab '{tid}'")),
                    Ok(_) => {}
                    Err(e) if closing_active && (e.contains("closed by peer") || e.contains("closed by remote") || e.contains("Broken pipe")) => {}
                    Err(e) => { s.cdp = None; return Err(e); }
                }
                if closing_active || !active_exists { s.active_target_id = None; s.cdp = None; }
                Ok(())
            })?;
        }
        if self.active_target_id().is_none() {
            let next = self.list_tabs().ok().and_then(|rem| rem.into_iter().find_map(|t| t.get("id").and_then(Value::as_str).map(ToString::to_string)));
            self.set_active_target_id(next);
        }
        Ok(json!({"ok": true, "closed_target_id": tid, "active_target_id": self.active_target_id()}))
    }

    fn execute_cdp_action(
        &self, op: &str, params: &Value, workspace_root: &Path, screenshot_out: Option<&Path>, cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let ws_url = self.resolve_active_ws_url()?;
        self.with_connected_session(&ws_url, |s| {
            match run_cdp_op(s.cdp.as_mut().unwrap(), op, params, workspace_root, screenshot_out, cancel) {
                Ok(v) => Ok(v),
                Err(first_err) => {
                    s.cdp = None;
                    let is_drop = !first_err.contains("cancelled")
                        && (first_err.contains("ws ") || first_err.contains("closed") || first_err.contains("Broken pipe"));
                    if is_drop && is_idempotent_read_cdp_op(op) {
                        s.cdp = Some(CdpSocket::connect(&ws_url)?);
                        run_cdp_op(s.cdp.as_mut().unwrap(), op, params, workspace_root, screenshot_out, cancel)
                            .inspect_err(|_| { s.cdp = None; })
                    } else {
                        Err(first_err)
                    }
                }
            }
        })
    }
}

fn is_idempotent_read_cdp_op(op: &str) -> bool {
    matches!(op, "status" | "snapshot" | "screenshot" | "console_logs" | "network_events"
        | "network_body" | "inspect_element" | "storage" | "tabs" | "accessibility_snapshot")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KeySpec { key: String, code: String, vk: i64, text: Option<String>, modifiers: i64 }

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
    if trimmed.is_empty() && raw_key != " " { return Err("browser press_key requires non-empty 'key'".into()); }
    let mut modifiers: i64 = 0;
    if let Some(arr) = modifiers_arg.and_then(Value::as_array) {
        for item in arr { if let Some(m) = item.as_str().and_then(modifier_bit) { modifiers |= m; } }
    } else if let Some(s) = modifiers_arg.and_then(Value::as_str) {
        for part in s.split(['+', ',', ' ']) { if let Some(m) = modifier_bit(part) { modifiers |= m; } }
    }
    let base_key = if raw_key != "+" && trimmed.contains('+') {
        let parts: Vec<&str> = trimmed.split('+').collect();
        let mut last_key = "";
        for (i, part) in parts.iter().enumerate() {
            if i + 1 < parts.len() { if let Some(b) = modifier_bit(part) { modifiers |= b; continue; } }
            last_key = part.trim();
        }
        if last_key.is_empty() { trimmed } else { last_key }
    } else if raw_key == " " { "Space" } else { trimmed };

    let has_cmd_or_ctrl = (modifiers & (2 | 4)) != 0;
    let (key, code, vk, text) = match base_key.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("Enter".into(), "Enter".into(), 13, Some("\r".into())),
        "tab" => ("Tab".into(), "Tab".into(), 9, None),
        "backspace" => ("Backspace".into(), "Backspace".into(), 8, None),
        "escape" | "esc" => ("Escape".into(), "Escape".into(), 27, None),
        "delete" | "del" => ("Delete".into(), "Delete".into(), 46, None),
        "space" | "spacebar" => (" ".into(), "Space".into(), 32, (!has_cmd_or_ctrl).then(|| " ".into())),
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
                let (code, vk) = ascii_key_code(ch);
                let ks = ch.to_string();
                (ks.clone(), code, vk, (!has_cmd_or_ctrl).then_some(ks))
            } else {
                (base_key.to_string(), base_key.to_string(), 0, None)
            }
        }
    };
    Ok(KeySpec { key, code, vk, text, modifiers })
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> (&str, bool) {
    if s.len() <= max_bytes { return (s, false); }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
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
            let url = params.get("url").and_then(Value::as_str).ok_or_else(|| "browser navigate requires 'url'".to_string())?;
            let wait_until = str_or(params, "wait_until", "load");
            let timeout_ms = u64_or(params, "timeout_ms", 10_000).clamp(200, 30_000);
            let prev_url = sock.eval_str("location.href", cancel);
            sock.buffers.events.retain(|ev| !matches!(ev.get("method").and_then(Value::as_str),
                Some("Page.loadEventFired" | "Page.domContentEventFired" | "Page.frameStoppedLoading")));
            let nav = sock.cdp("Page.navigate", json!({"url": url}), cancel)?;
            if let Some(err_text) = trimmed_str(&nav, "errorText") {
                return Err(format!("browser navigate failed ({url}): {err_text}"));
            }
            if wait_until != "none" && nav.get("loaderId").is_some() {
                let (target_event, target_state) = if wait_until == "domcontentloaded" {
                    ("Page.domContentEventFired", "interactive")
                } else { ("Page.loadEventFired", "complete") };
                let (started, deadline) = (Instant::now(), Instant::now() + Duration::from_millis(timeout_ms));
                while Instant::now() < deadline {
                    if is_cancelled(cancel) { return Err("browser navigate cancelled".into()); }
                    sock.drain_events(Duration::from_millis(60), cancel);
                    if sock.buffers.events.iter().any(|ev| {
                        let m = str_or(ev, "method", "");
                        m == target_event || (wait_until == "domcontentloaded" && m == "Page.loadEventFired")
                    }) { break; }
                    if started.elapsed() >= Duration::from_millis(150) {
                        let cur = sock.eval_str("location.href", cancel);
                        if (!cur.is_empty() && cur != prev_url) || started.elapsed() >= Duration::from_millis(500) {
                            let ready = sock.eval_str("document.readyState", cancel);
                            if ready == "complete" || (target_state == "interactive" && ready == "interactive") { break; }
                        }
                    }
                }
            }
            let _ = sock.send_cmd("Emulation.setFocusEmulationEnabled", json!({"enabled": true}), cancel, Duration::from_secs(3));
            let (title, cur_url) = (sock.eval_str("document.title", cancel), sock.eval_str("location.href", cancel));
            Ok(json!({"ok": true, "url": if cur_url.is_empty() { url.to_string() } else { cur_url }, "title": title, "frameId": nav.get("frameId")}))
        }
        "go_back" | "go_forward" => {
            let is_back = op == "go_back";
            let hist = sock.cdp("Page.getNavigationHistory", json!({}), cancel)?;
            let target_idx = hist.get("currentIndex").and_then(Value::as_i64).unwrap_or(0) + if is_back { -1 } else { 1 };
            let entry_id = (target_idx >= 0)
                .then(|| hist.get("entries").and_then(Value::as_array)?.get(target_idx as usize)?.get("id")?.as_i64()).flatten();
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
            let mut p = json!({"accept": accept});
            if let Some(txt) = params.get("prompt_text").and_then(Value::as_str) { p["promptText"] = json!(txt); }
            sock.cdp("Page.handleJavaScriptDialog", p, cancel)?;
            Ok(json!({"ok": true, "accept": accept}))
        }
        "snapshot" => sock.eval_value(&snapshot_script(), cancel),
        "click" => {
            let button = str_or(params, "button", "left");
            let clicks = params.get("click_count").or_else(|| params.get("clicks")).and_then(Value::as_i64).unwrap_or(1).clamp(1, 3);
            let (x, y, tag) = if let (true, Some(px), Some(py)) = (
                ref_id.is_none() && selector.is_none(),
                params.get("x").and_then(Value::as_f64), params.get("y").and_then(Value::as_f64),
            ) {
                (px, py, "coordinate".to_string())
            } else {
                let info = match sock.resolve_center(ref_id, selector, cancel)? { Ok(v) => v, Err(nf) => return Ok(nf) };
                (f64_or(&info, "x", 0.0), f64_or(&info, "y", 0.0), str_or(&info, "tag", "").to_string())
            };
            sock.dispatch_click(x, y, button, clicks, cancel)?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": tag, "button": button, "click_count": clicks}))
        }
        "type_text" | "type" => {
            let (text, clear, submit) = (str_or(params, "text", ""), bool_or(params, "clear", false), bool_or(params, "submit", false));
            let targeted = ref_id.is_some() || selector.is_some();
            if targeted {
                let info = match sock.resolve_center(ref_id, selector, cancel)? { Ok(v) => v, Err(nf) => return Ok(nf) };
                sock.dispatch_click(f64_or(&info, "x", 0.0), f64_or(&info, "y", 0.0), "left", 1, cancel)?;
            }
            let finder = resolve_element_js(ref_id, selector);
            // A page may move focus while it is clicked. Text meant for one field must not land in another,
            // and a password field only takes text aimed at it. A label or button may still open its own field.
            let check = |select: bool| format!(
                r#"(()=>{{let e=document.activeElement;while(e){{const n=e.shadowRoot?.activeElement||e.contentDocument?.activeElement;if(!n)break;e=n;}}if(!e||e.disabled||e.readOnly)return{{ok:false}};const tag=(e.tagName||'').toLowerCase(),role=((e.getAttribute&&e.getAttribute('role'))||'').toLowerCase(),textFields='textarea,input:not([type]),input:is([type=text],[type=email],[type=url],[type=tel],[type=search],[type=password],[type=number])',field=e.matches(textFields),isTextField=Boolean(field||e.isContentEditable),hasTab=Boolean(e.hasAttribute&&e.hasAttribute('tabindex')&&parseInt(e.getAttribute('tabindex'),10)>=0&&tag!=='body'&&tag!=='html'),isTerm=Boolean(tag==='canvas'||role==='textbox'||role==='application'||(e.classList&&(e.classList.contains('xterm-helper-textarea')||e.classList.contains('xterm')||e.classList.contains('xterm-screen')))||hasTab),okFocus=isTextField||isTerm;if({targeted}){{const target={finder},mt=Boolean(target&&(e===target||(typeof target.contains==='function'&&target.contains(e))));if(!mt&&target?.control!==e&&((target&&(target.isContentEditable||target.matches(textFields)))||e.type==='password'))return{{ok:false}};if(!okFocus&&!(mt&&tag!=='body'&&tag!=='html'&&!['a','button','select','summary','option'].includes(tag)))return{{ok:false}};}}else if(!okFocus)return{{ok:false}};if({select}&&isTextField){{if(field)e.select();else{{const r=e.ownerDocument.createRange();r.selectNodeContents(e);const s=e.ownerDocument.getSelection();s.removeAllRanges();s.addRange(r);}}}}return{{ok:true,mode:isTextField?'text_field':'terminal'}};}})()"#
            );
            let focus_info = sock.eval_value(&check(clear), cancel)?;
            if focus_info.get("ok") != Some(&Value::Bool(true)) {
                return Ok(json!({"ok": false, "error": "no matching focused editable field; take a fresh snapshot"}));
            }
            let focus_mode = str_or(&focus_info, "mode", "text_field");
            if !text.is_empty() {
                if focus_mode == "terminal" { sock.dispatch_terminal_text(text, cancel)?; }
                else { sock.cdp("Input.insertText", json!({"text": text}), cancel)?; }
            } else if clear && focus_mode == "text_field" {
                sock.dispatch_key(&resolve_key_spec("Backspace", None)?, cancel)?;
            }
            if submit {
                if sock.eval_value(&check(false), cancel)?.get("ok") != Some(&Value::Bool(true)) {
                    return Ok(json!({"ok": false, "typed_len": text.chars().count(), "submitted": false, "error": "focus changed after input; inspect the page before submitting"}));
                }
                sock.dispatch_key(&resolve_key_spec("Enter", None)?, cancel)?;
            }
            Ok(json!({"ok": true, "typed_len": text.chars().count(), "submitted": submit}))
        }
        "upload_file" => {
            let mut raw_paths: Vec<String> = trimmed_str(params, "path").into_iter().map(ToString::to_string).collect();
            if let Some(arr) = params.get("paths").and_then(Value::as_array) {
                raw_paths.extend(arr.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string));
            }
            if raw_paths.is_empty() { return Err("browser upload_file requires 'path' or 'paths'".into()); }
            let mut verified = Vec::with_capacity(raw_paths.len());
            for raw in &raw_paths {
                let p = Path::new(raw);
                let canonical = canonicalize_nearest_ancestor(&if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) });
                if !path_within_workspace(workspace_root, &canonical) {
                    return Err(format!("upload_file path '{raw}' escapes workspace boundary"));
                }
                let meta = fs::symlink_metadata(&canonical).map_err(|e| format!("upload_file cannot stat '{raw}': {e}"))?;
                if !meta.file_type().is_file() { return Err(format!("upload_file target '{raw}' is not a regular file")); }
                verified.push(canonical.display().to_string());
            }
            let _ = sock.cdp("DOM.enable", json!({}), cancel);
            let _ = sock.cdp("DOM.getDocument", json!({"depth": 1}), cancel);
            let eval_res = sock.cdp("Runtime.evaluate", json!({"expression": resolve_element_js(ref_id, selector), "returnByValue": false}), cancel)?;
            let Some(object_id) = eval_res.pointer("/result/objectId").and_then(Value::as_str) else {
                return Ok(json!({"ok": false, "error": "file input element not found"}));
            };
            sock.cdp("DOM.setFileInputFiles", json!({"objectId": object_id, "files": verified}), cancel)?;
            Ok(json!({"ok": true, "files": verified}))
        }
        "eval" => {
            let expr = params.get("expression").or_else(|| params.get("script")).and_then(Value::as_str).unwrap_or("");
            Ok(json!({"ok": true, "value": sock.eval_value(expr, cancel)?}))
        }
        "scroll" => {
            let target = if ref_id.is_some() { resolve_element_js(ref_id, None) } else { "null".into() };
            let args = json!({"ref": ref_id, "selector": selector, "x": params["x"], "y": params["y"],
                "delta_x": params["delta_x"], "delta_y": params["delta_y"], "direction": params["direction"], "amount": params["amount"]});
            sock.eval_value(&format!("({SCROLL_JS})({args},{target})"), cancel)
        }
        "press_key" => {
            let spec = resolve_key_spec(str_or(params, "key", ""), params.get("modifiers"))?;
            sock.dispatch_key(&spec, cancel)?;
            Ok(json!({"ok": true, "key": spec.key, "code": spec.code, "windowsVirtualKeyCode": spec.vk, "modifiers": spec.modifiers}))
        }
        "hover" => {
            let info = match sock.resolve_center(ref_id, selector, cancel)? { Ok(v) => v, Err(nf) => return Ok(nf) };
            let (x, y) = (f64_or(&info, "x", 0.0), f64_or(&info, "y", 0.0));
            sock.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y}), cancel)?;
            Ok(json!({"ok": true, "x": x, "y": y, "tag": info.get("tag")}))
        }
        "drag" => {
            let src_ref = params.get("source_ref").or_else(|| params.get("ref")).and_then(Value::as_str);
            let src_sel = params.get("source_selector").or_else(|| params.get("selector")).and_then(Value::as_str);
            let dst_ref = params.get("target_ref").and_then(Value::as_str);
            let dst_sel = params.get("target_selector").or_else(|| params.get("to_selector")).and_then(Value::as_str);
            let di = sock.eval_value(&resolve_drag_centers_js(src_ref, src_sel, dst_ref, dst_sel), cancel)?;
            if di.get("ok") != Some(&Value::Bool(true)) { return Ok(di); }
            let (x1, y1, x2, y2) = (f64_or(&di, "x1", 0.0), f64_or(&di, "y1", 0.0), f64_or(&di, "x2", 0.0), f64_or(&di, "y2", 0.0));
            sock.dispatch_mouse("mouseMoved", x1, y1, None, 0, None, cancel)?;
            sock.dispatch_mouse("mousePressed", x1, y1, Some("left"), 1, Some(1), cancel)?;
            for s in 1..=5 {
                let t = (s as f64) / 5.0;
                sock.dispatch_mouse("mouseMoved", x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, Some("left"), 1, None, cancel)?;
            }
            sock.dispatch_mouse("mouseReleased", x2, y2, Some("left"), 0, Some(1), cancel)?;
            Ok(json!({"ok": true, "from": [x1, y1], "to": [x2, y2]}))
        }
        "select_option" => {
            let finder = resolve_element_js(ref_id, selector);
            let vj = json_str_lit(params.get("value").and_then(Value::as_str));
            let lj = json_str_lit(params.get("option_label").or_else(|| params.get("label")).or_else(|| params.get("text")).and_then(Value::as_str));
            let js = format!(
                r#"(()=>{{const e={finder};if(!e||e.tagName.toLowerCase()!=='select')return{{ok:false,error:'select element not found'}};const tv={vj},tl={lj};let matched=null;for(const o of Array.from(e.options)){{if((tv!==null&&o.value===tv)||(tl!==null&&(o.label||o.text||'').trim()===tl.trim())){{const d=Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype,'value');if(d&&typeof d.set==='function')d.set.call(e,o.value);else e.value=o.value;o.selected=true;matched={{value:o.value,label:o.text}};break;}}}}if(!matched)return{{ok:false,error:'matching option not found'}};e.dispatchEvent(new Event('input',{{bubbles:true,composed:true}}));e.dispatchEvent(new Event('change',{{bubbles:true,composed:true}}));return{{ok:true,selected:matched}};}})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "set_checked" => {
            let (finder, checked) = (resolve_element_js(ref_id, selector), bool_or(params, "checked", true));
            let js = format!(
                r#"(()=>{{const e={finder};if(!e)return{{ok:false,error:'checkbox/radio/switch element not found'}};const desired={checked},tag=(e.tagName||'').toLowerCase(),role=(e.getAttribute('role')||'').toLowerCase();if(tag==='input'&&(e.type==='checkbox'||e.type==='radio')){{const d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'checked');if(d&&typeof d.set==='function')d.set.call(e,desired);else e.checked=desired;e.dispatchEvent(new Event('input',{{bubbles:true,composed:true}}));e.dispatchEvent(new Event('change',{{bubbles:true,composed:true}}));return{{ok:true,checked:!!e.checked}};}}if(role==='switch'||role==='checkbox'||role==='radio'||e.hasAttribute('aria-checked')){{if((e.getAttribute('aria-checked')==='true')!==desired)e.click();let after=e.getAttribute('aria-checked')==='true';if(after!==desired){{e.setAttribute('aria-checked',desired?'true':'false');e.dispatchEvent(new Event('input',{{bubbles:true,composed:true}}));e.dispatchEvent(new Event('change',{{bubbles:true,composed:true}}));after=e.getAttribute('aria-checked')==='true';}}return{{ok:true,checked:after}};}}return{{ok:false,error:'target element is not a checkbox, radio, or ARIA switch'}};}})()"#
            );
            sock.eval_value(&js, cancel)
        }
        "wait_for" => {
            let (sel, txt, url_sub) = (params.get("selector").and_then(Value::as_str), params.get("text").and_then(Value::as_str), trimmed_str(params, "url_contains"));
            let (hidden, net_idle, timeout_ms) = (bool_or(params, "hidden", false), bool_or(params, "network_idle", false), u64_or(params, "timeout_ms", 5000).clamp(100, 30_000));
            let (sj, tj, uj) = (json_str_lit(sel), json_str_lit(txt), json_str_lit(url_sub));
            let js = format!(
                r#"(()=>{{const sel={sj},txt={tj},u={uj},h={hidden};let sOk=true;if(sel){{const el=document.querySelector(sel);if(h){{if(!el)sOk=true;else{{const r=el.getBoundingClientRect(),cs=window.getComputedStyle(el);sOk=!cs||cs.display==='none'||cs.visibility==='hidden'||parseFloat(cs.opacity||'1')===0||(r.width<1&&r.height<1);}}}}else sOk=Boolean(el);}}return Boolean(sOk&&(txt?(document.body?.innerText||'').includes(txt):true)&&(u?location.href.includes(u):true));}})()"#
            );
            let (started, deadline) = (Instant::now(), Instant::now() + Duration::from_millis(timeout_ms));
            let (mut idle_since, mut matched) = (None, false);
            while Instant::now() < deadline {
                if is_cancelled(cancel) { return Err("browser wait_for cancelled".into()); }
                if net_idle {
                    sock.drain_events(Duration::from_millis(50), cancel);
                    if sock.buffers.in_flight_network_count() == 0 { idle_since.get_or_insert_with(Instant::now); } else { idle_since = None; }
                }
                let idle_ok = !net_idle || idle_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(500));
                if idle_ok && sock.eval_value(&js, cancel).ok() == Some(Value::Bool(true)) { matched = true; break; }
                if !net_idle { std::thread::sleep(Duration::from_millis(100)); }
            }
            Ok(json!({"ok": matched, "matched": matched, "elapsed_ms": started.elapsed().as_millis() as u64,
                "selector": sel, "text": txt, "url_contains": url_sub, "hidden": hidden, "network_idle": net_idle}))
        }
        "accessibility_snapshot" => {
            let _ = sock.cdp("Accessibility.enable", json!({}), cancel);
            let tree = sock.cdp("Accessibility.getFullAXTree", json!({"depth": 6}), cancel)?;
            let nodes: Vec<Value> = tree.get("nodes").and_then(Value::as_array).into_iter().flatten()
                .filter(|n| !bool_or(n, "ignored", false))
                .filter_map(|n| {
                    let (role, name) = (n.pointer("/role/value").and_then(Value::as_str).unwrap_or(""), n.pointer("/name/value").and_then(Value::as_str).unwrap_or(""));
                    if role.is_empty() && name.is_empty() { return None; }
                    let mut m = serde_json::Map::new();
                    if let Some(id) = n.get("nodeId") { m.insert("nodeId".into(), id.clone()); }
                    if !role.is_empty() { m.insert("role".into(), json!(role)); }
                    if !name.is_empty() { m.insert("name".into(), json!(name.chars().take(100).collect::<String>())); }
                    if let Some(v) = n.pointer("/value/value").filter(|v| !v.is_null() && v.as_str() != Some("")) {
                        m.insert("value".into(), v.clone());
                    }
                    Some(Value::Object(m))
                }).take(120).collect();
            Ok(json!({"ok": true, "node_count": nodes.len(), "nodes": nodes}))
        }
        "console_logs" => {
            let dur_ms = u64_or(params, "duration_ms", 200).min(5000);
            if dur_ms > 0 { sock.drain_events(Duration::from_millis(dur_ms), cancel); }
            let limit = u64_or(params, "limit", 40).clamp(1, 100) as usize;
            let (raw_logs, total) = sock.buffers.query_console(
                params.get("level").and_then(Value::as_str),
                params.get("filter").or_else(|| params.get("text")).and_then(Value::as_str),
                limit, bool_or(params, "clear", false),
            );
            // Enforce <= 16 KiB UTF-8 byte budget so routine console_logs stay well below 24 KiB spill threshold.
            const MAX_DIAG_BYTES: usize = 16 * 1024;
            let (mut logs, mut bytes_used, mut truncated) = (Vec::new(), 0usize, total > raw_logs.len());
            for mut entry in raw_logs.into_iter().rev() {
                if let Some(obj) = entry.as_object_mut() {
                    obj.retain(|_, v| !v.is_null() && v != "" && !v.as_array().is_some_and(Vec::is_empty));
                    if let Some(u) = obj.get("url").and_then(Value::as_str).map(ToOwned::to_owned) {
                        let (clipped, _) = truncate_utf8_bytes(&u, 256);
                        obj.insert("url".into(), json!(clipped));
                    }
                }
                let cost = entry.to_string().len() + 2;
                if !logs.is_empty() && bytes_used + cost > MAX_DIAG_BYTES {
                    truncated = true;
                    break;
                }
                bytes_used += cost;
                logs.push(entry);
            }
            logs.reverse();
            let dialogs: Vec<Value> = sock.buffers.dialogs.iter().cloned().collect();
            let mut out = json!({"ok": true, "count": logs.len(), "total_buffered": total, "logs": logs});
            if truncated { out["truncated"] = json!(true); }
            if !dialogs.is_empty() { out["dialogs"] = json!(dialogs); }
            Ok(out)
        }
        "network_events" => {
            let dur_ms = u64_or(params, "duration_ms", 200).min(5000);
            let raw_resources = sock.eval_value(
                "performance.getEntriesByType('resource').slice(-40).map(e=>({name:String(e.name||'').slice(0,200),initiatorType:e.initiatorType,duration_ms:Math.round(e.duration),transferSize:e.transferSize||0,responseStatus:e.responseStatus||null}))",
                cancel,
            ).unwrap_or_else(|_| json!([]));
            if dur_ms > 0 { sock.drain_events(Duration::from_millis(dur_ms), cancel); }
            let limit = u64_or(params, "limit", 40).clamp(1, 100) as usize;
            let include_headers = bool_or(params, "include_headers", false);
            let (raw_live, total) = sock.buffers.query_network(
                bool_or(params, "failed_only", false),
                params.get("min_status").and_then(Value::as_u64).map(|s| s.min(u16::MAX as u64) as u16),
                params.get("filter").or_else(|| params.get("url_contains")).and_then(Value::as_str),
                params.get("method").and_then(Value::as_str), params.get("resource_type").and_then(Value::as_str),
                limit, bool_or(params, "clear", false), include_headers,
            );
            const MAX_NET_EVENTS_BYTES: usize = 12 * 1024;
            const MAX_NET_RESOURCES_BYTES: usize = 4 * 1024;
            let (mut live, mut ev_bytes, mut truncated) = (Vec::new(), 0usize, total > raw_live.len());
            for mut entry in raw_live.into_iter().rev() {
                if let Some(obj) = entry.as_object_mut() {
                    obj.retain(|_, v| !v.is_null() && v != "");
                    if let Some(u) = obj.get("url").and_then(Value::as_str).map(ToOwned::to_owned) {
                        let (clipped, _) = truncate_utf8_bytes(&u, 256);
                        obj.insert("url".into(), json!(clipped));
                    }
                }
                let cost = entry.to_string().len() + 2;
                if !live.is_empty() && ev_bytes + cost > MAX_NET_EVENTS_BYTES {
                    truncated = true;
                    break;
                }
                ev_bytes += cost;
                live.push(entry);
            }
            live.reverse();
            let mut resources = Vec::new();
            let mut res_bytes = 0usize;
            if let Some(arr) = raw_resources.as_array() {
                for item in arr.iter().rev() {
                    let cost = item.to_string().len() + 2;
                    if !resources.is_empty() && res_bytes + cost > MAX_NET_RESOURCES_BYTES {
                        truncated = true;
                        break;
                    }
                    res_bytes += cost;
                    resources.push(item.clone());
                }
                resources.reverse();
            }
            let mut out = json!({"ok": true, "resource_count": resources.len(),
                "live_count": live.len(), "total_buffered": total, "resources": resources, "events": live});
            if truncated { out["truncated"] = json!(true); }
            Ok(out)
        }
        "network_body" => {
            let request_id = trimmed_str(params, "request_id").ok_or_else(|| "browser network_body requires 'request_id'".to_string())?;
            let res = sock.cdp("Network.getResponseBody", json!({"requestId": request_id}), cancel)?;
            let raw_body = str_or(&res, "body", "");
            let (body_slice, truncated) = truncate_utf8_bytes(raw_body, MAX_NETWORK_BODY_BYTES);
            Ok(json!({"ok": true, "request_id": request_id, "body": body_slice,
                "base64_encoded": bool_or(&res, "base64Encoded", false), "total_bytes": raw_body.len(), "truncated": truncated}))
        }
        "inspect_element" => {
            if ref_id.is_none() && selector.is_none() { return Err("browser inspect_element requires 'ref' or 'selector'".into()); }
            sock.eval_value(&inspect_element_js(ref_id, selector), cancel)
        }
        "storage" => {
            let cookies_res = sock.cdp("Network.getCookies", json!({}), cancel).unwrap_or_else(|_| json!({"cookies": []}));
            let cookies: Vec<Value> = cookies_res.get("cookies").and_then(Value::as_array).into_iter().flatten().take(40).map(|c| {
                let val = str_or(c, "value", "");
                let (preview, truncated) = truncate_utf8_bytes(val, 128);
                json!({"name": c.get("name"), "value": preview, "value_len": val.len(), "value_truncated": truncated,
                    "domain": c.get("domain"), "path": c.get("path"), "httpOnly": c.get("httpOnly"),
                    "secure": c.get("secure"), "sameSite": c.get("sameSite"), "expires": c.get("expires")})
            }).collect();
            let ws = sock.eval_value(
                "(()=>{const rd=s=>{const o={};try{for(let i=0,n=Math.min(s.length,40);i<n;i++){const k=s.key(i);if(k!==null)o[k]=String(s.getItem(k)||'').slice(0,256);}}catch(e){return{__error:String(e)};}return o;};return{origin:location.origin||'',localStorage:rd(window.localStorage),sessionStorage:rd(window.sessionStorage)};})()",
                cancel,
            ).unwrap_or_else(|_| json!({"localStorage": {}, "sessionStorage": {}}));
            Ok(json!({"ok": true, "origin": ws.get("origin").cloned().unwrap_or_else(|| json!("")),
                "cookie_count": cookies.len(), "cookies": cookies,
                "localStorage": ws.get("localStorage").cloned().unwrap_or_else(|| json!({})),
                "sessionStorage": ws.get("sessionStorage").cloned().unwrap_or_else(|| json!({}))}))
        }
        "emulate" => {
            let mut applied = serde_json::Map::from_iter([("ok".into(), Value::Bool(true))]);
            if bool_or(params, "reset", false) {
                sock.cdp("Emulation.clearDeviceMetricsOverride", json!({}), cancel)?;
                let _ = sock.cdp("Emulation.setEmulatedMedia", json!({"media": "", "features": []}), cancel);
                applied.insert("reset".into(), Value::Bool(true));
                return Ok(Value::Object(applied));
            }
            let (width, height) = (params.get("width").and_then(Value::as_i64), params.get("height").and_then(Value::as_i64));
            if width.is_some() || height.is_some() {
                let (w, h, dsf, mobile) = (width.unwrap_or(1280).clamp(200, 7680), height.unwrap_or(720).clamp(200, 4320), f64_or(params, "device_scale_factor", 1.0), bool_or(params, "mobile", false));
                sock.cdp("Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": dsf.clamp(0.5, 4.0), "mobile": mobile}), cancel)?;
                applied.extend([("width".into(), json!(w)), ("height".into(), json!(h)), ("device_scale_factor".into(), json!(dsf)), ("mobile".into(), json!(mobile))]);
            }
            if let Some(scheme) = trimmed_str(params, "color_scheme") {
                let norm = match scheme.to_ascii_lowercase().as_str() {
                    "dark" => "dark", "light" => "light", "no-preference" => "no-preference",
                    other => return Err(format!("unsupported color_scheme '{other}'; expected 'dark' or 'light'")),
                };
                sock.cdp("Emulation.setEmulatedMedia", json!({"features": [{"name": "prefers-color-scheme", "value": norm}]}), cancel)?;
                applied.insert("color_scheme".into(), json!(norm));
            }
            Ok(Value::Object(applied))
        }
        "screenshot" => {
            let (annotate, full_page) = (bool_or(params, "annotate", false), bool_or(params, "full_page", false));
            let mut annotated_count = 0u64;
            if annotate {
                let _ = sock.eval_value(&snapshot_script(), cancel);
                annotated_count = sock.eval_value(&som_show_overlay_js(), cancel).ok().and_then(|v| v.as_u64()).unwrap_or(0);
            }
            let mut cap_params = json!({"format": "png"});
            if full_page { cap_params["captureBeyondViewport"] = json!(true); cap_params["fromSurface"] = json!(true); }
            let mut clipped = false;
            if ref_id.is_some() || selector.is_some() {
                let info = match sock.resolve_center(ref_id, selector, cancel)? {
                    Ok(v) => v,
                    Err(nf) => { if annotate { let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel); } return Ok(nf); }
                };
                cap_params["clip"] = json!({
                    "x": (f64_or(&info, "left", 0.0) + f64_or(&info, "scrollX", 0.0)).max(0.0),
                    "y": (f64_or(&info, "top", 0.0) + f64_or(&info, "scrollY", 0.0)).max(0.0),
                    "width": f64_or(&info, "width", 1.0).max(1.0), "height": f64_or(&info, "height", 1.0).max(1.0), "scale": 1
                });
                clipped = true;
            }
            let cap_res = sock.cdp("Page.captureScreenshot", cap_params, cancel);
            if annotate { let _ = sock.eval_value(SOM_HIDE_OVERLAY_JS, cancel); }
            let cap = cap_res?;
            let b64 = cap.get("data").and_then(Value::as_str).ok_or_else(|| "CDP Page.captureScreenshot returned no data".to_string())?;
            let raw = B64.decode(b64).map_err(|e| format!("invalid base64 screenshot from CDP: {e}"))?;
            let out_path = screenshot_out.ok_or_else(|| "missing screenshot output path".to_string())?;
            fs::write(out_path, &raw).map_err(|e| format!("failed to write browser screenshot: {e}"))?;
            Ok(json!({"ok": true, "bytes": raw.len(), "annotated": annotate, "annotated_refs": annotated_count, "full_page": full_page, "element_clipped": clipped}))
        }
        other => Err(format!("unsupported CDP op '{other}'")),
    }
}

fn is_blocked_metadata_ipv4(v4: std::net::Ipv4Addr) -> bool {
    v4.is_link_local()
        || v4.is_unspecified()
        || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
}

fn is_blocked_metadata_ipv6(v6: std::net::Ipv6Addr) -> bool {
    v6.is_unspecified()
        || (v6.segments()[0] & 0xffc0) == 0xfe80
        || v6 == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        || v6.to_ipv4_mapped().is_some_and(is_blocked_metadata_ipv4)
}

fn resolve_dns_with_timeout(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<std::net::SocketAddr>, String> {
    use std::net::ToSocketAddrs;
    let host_owned = host.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let res = (host_owned.as_str(), port)
            .to_socket_addrs()
            .map(|iter| iter.collect::<Vec<_>>());
        let _ = tx.send(res);
    });
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("browser DNS validation cancelled".into());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(format!("DNS lookup timed out for '{host}'"));
        }
        match rx.recv_timeout(rem.min(Duration::from_millis(50))) {
            Ok(Ok(addrs)) => return Ok(addrs),
            Ok(Err(_)) => return Ok(Vec::new()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
        }
    }
}

fn validate_browser_url(raw: &str, network_allowed: bool, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") { return Err("browser navigate only allows http:// and https:// URLs".into()); }
    if !parsed.username().is_empty() || parsed.password().is_some() { return Err("URL userinfo is not allowed in browser navigate".into()); }
    match parsed.host() {
        Some(Host::Ipv4(v4)) if is_blocked_metadata_ipv4(v4) => return Err(format!("browser navigation to metadata/unspecified address '{v4}' is blocked")),
        Some(Host::Ipv6(v6)) if is_blocked_metadata_ipv6(v6) =>
            return Err(format!("browser navigation to metadata/unspecified IPv6 address '{v6}' is blocked")),
        Some(Host::Domain(d)) => {
            let low = d.trim_end_matches('.').to_ascii_lowercase();
            if matches!(
                low.as_str(),
                "metadata.google.internal"
                    | "metadata.goog"
                    | "instance-data"
                    | "169.254.169.254"
                    | "100.100.100.200"
                    | "metadata.tencentyun.com"
                    | "metadata.azure.com"
                    | "metadata.packet.net"
            ) || low.ends_with(".metadata.google.internal") {
                return Err(format!("browser navigation to cloud metadata host '{d}' is blocked"));
            }
            // Reject domains that resolve to cloud metadata / link-local / unspecified IPs (off-thread with deadline + cancel).
            let port = parsed.port_or_known_default().unwrap_or(80);
            for sa in resolve_dns_with_timeout(&low, port, Duration::from_secs(5), cancel)? {
                let blocked = match sa.ip() {
                    std::net::IpAddr::V4(v4) => is_blocked_metadata_ipv4(v4),
                    std::net::IpAddr::V6(v6) => is_blocked_metadata_ipv6(v6),
                };
                if blocked {
                    return Err(format!("browser navigation to host '{d}' resolving to blocked metadata address '{}' is blocked", sa.ip()));
                }
            }
        }
        None => return Err("browser URL missing host".into()),
        _ => {}
    }
    if !network_allowed {
        let is_loopback = match parsed.host() {
            Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(v4)) => v4.is_loopback(),
            Some(Host::Ipv6(v6)) => v6.is_loopback(),
            None => false,
        };
        if !is_loopback { return Err("browser navigation to non-loopback host blocked by network policy".into()); }
    }
    Ok(())
}

fn find_chromium_binary() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    #[cfg(not(target_os = "windows"))]
    candidates.extend([
        "google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "brave-browser",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Arc.app/Contents/MacOS/Arc",
    ].map(String::from));
    #[cfg(target_os = "windows")]
    {
        candidates.extend(["chrome.exe", "msedge.exe", "brave.exe"].map(String::from));
        for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                for rel in [r"Google\Chrome\Application\chrome.exe", r"Microsoft\Edge\Application\msedge.exe", r"BraveSoftware\Brave-Browser\Application\brave.exe"] {
                    candidates.push(root.join(rel).display().to_string());
                }
            }
        }
        candidates.extend([
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        ].map(String::from));
    }
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    #[cfg(target_os = "windows")]
    let pathext: Vec<String> = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';').map(str::trim).filter(|s| !s.is_empty())
        .map(|s| if s.starts_with('.') { s.to_ascii_lowercase() } else { format!(".{}", s.to_ascii_lowercase()) }).collect();

    for c in candidates {
        if Path::new(&c).is_file() { return Some(c); }
        if c.contains('/') || c.contains('\\') { continue; }
        for dir in &path_dirs {
            let direct = dir.join(&c);
            if direct.is_file() { return Some(direct.display().to_string()); }
            #[cfg(target_os = "windows")]
            if Path::new(&c).extension().is_none() {
                for ext in &pathext {
                    let with_ext = dir.join(format!("{c}{ext}"));
                    if with_ext.is_file() { return Some(with_ext.display().to_string()); }
                }
            }
        }
    }
    None
}

fn allocate_loopback_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?.local_addr().map_err(|e| e.to_string()).map(|a| a.port())
}

const MANAGED_CDP_ACTIONS: &[&str] = &[
    "navigate", "go_back", "go_forward", "reload", "snapshot", "click", "type_text", "type",
    "eval", "scroll", "press_key", "hover", "drag", "select_option", "set_checked", "upload_file",
    "handle_dialog", "wait_for", "accessibility_snapshot", "console_logs", "network_events",
    "network_body", "inspect_element", "storage", "emulate",
];
const BROWSER_SESSION_ACTIONS: &[&str] = &["screenshot", "tabs", "new_tab", "close_tab", "switch_page"];

fn default_managed_headless(args: &Value) -> bool {
    if let Some(explicit) = args.get("headless").and_then(Value::as_bool) { return explicit; }
    if let Ok(v) = std::env::var("NOLA_BROWSER_HEADLESS") {
        match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => return true,
            "0" | "false" | "no" => return false,
            _ => {}
        }
    }
    if std::env::var_os("CI").is_some() { return true; }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    { false }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    { std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() }
}

fn cdp_payload_result(payload: Value, err_code: &str, default_err: &str, ok_summary: impl Into<String>) -> ToolExecutionResult {
    if payload.get("ok") == Some(&Value::Bool(false)) {
        let msg = payload.pointer("/error/message").and_then(Value::as_str)
            .unwrap_or_else(|| str_or(&payload, "error", default_err)).to_string();
        ToolExecutionResult::err_structured(err_code, msg, Some(payload))
    } else {
        ToolExecutionResult::ok_structured(payload, ok_summary)
    }
}

fn execute_attached_browser(ctx: &ToolContext, action: &str, args: &Value) -> ToolExecutionResult {
    let timeout_ms = u64_or(args, "timeout_ms", 15_000).clamp(100, 30_000);
    let mut cmd = args.clone();
    let Some(obj) = cmd.as_object_mut() else {
        return ToolExecutionResult::err_structured("invalid_param", "expected browser arguments", None);
    };
    obj.remove("args");
    obj.insert("nola_owner_id".into(), json!(ctx.session_id));
    if trimmed_str(args, "ref").is_some() {
        return ToolExecutionResult::err_structured("invalid_param", "attached requires a selector from snapshot, not a managed ref", None);
    }
    obj.remove("ref");
    let operation = match action {
        "status" => "status",
        "tabs" => "list_pages",
        "snapshot" => "inspect",
        "inspect_element" => "dom_snapshot",
        "navigate" | "new_tab" => {
            if trimmed_str(args, "url").is_none() {
                return ToolExecutionResult::err_structured("missing_param", "attached navigation requires url", None);
            }
            obj.insert("new_tab".into(), json!(action == "new_tab"));
            "open_page"
        }
        "switch_page" => {
            if let Some(raw_tab_index) = args.get("tab_index") {
                obj.remove("tab_index");
                let Some(index) = raw_tab_index.as_u64() else {
                    return ToolExecutionResult::err_structured("invalid_param", "switch_page tab_index must be a non-negative 0-based integer", None);
                };
                obj.insert("index".into(), json!(index.saturating_add(1)));
            } else if let Some(url) = trimmed_str(args, "url_substring") {
                obj.remove("url_substring");
                obj.insert("url".into(), json!(url));
            }
            "switch_page"
        }
        "type" => "type_text",
        "storage" => "storage_state",
        "click" | "type_text" | "scroll" | "press_key" | "hover" | "drag" | "select_option"
        | "set_checked" | "wait_for" | "accessibility_snapshot" | "console_logs"
        | "network_events" | "screenshot" => action,
        _ => return ToolExecutionResult::err_structured(
            "unsupported_action",
            format!("Action '{action}' is unavailable in attached Chrome. Keep the requested target and report the limitation."),
            None,
        ),
    };
    match operation {
        "type_text" => {
            obj.insert("clear_first".into(), json!(bool_or(args, "clear", false)));
            obj.insert("press_enter".into(), json!(bool_or(args, "submit", false)));
        }
        "select_option" if trimmed_str(args, "option_label").is_none() && trimmed_str(args, "selector").is_some() => {
            if let Some(label) = trimmed_str(args, "label") { obj.insert("option_label".into(), json!(label)); }
        }
        "wait_for" if args.get("hidden").and_then(Value::as_bool) == Some(true) && args.get("exists").is_none() => {
            obj.insert("exists".into(), json!(false));
        }
        "console_logs" | "network_events" => {
            if let Some(level) = trimmed_str(args, "level") {
                let tr = match level.to_ascii_lowercase().as_str() {
                    "error" | "errors" | "exception" => "errors",
                    "warn" | "warning" | "warnings" => "warnings",
                    _ => "all",
                };
                obj.insert("level".into(), json!(tr));
            }
            if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
                obj.entry("max_entries").or_insert_with(|| json!(limit));
            }
        }
        _ => {}
    }
    obj.insert("action".into(), json!(operation));
    obj.insert("screenshot".into(), json!(action == "screenshot"));
    let bridge_result = if ctx.browser.native_bridge().is_locally_connected() {
        ctx.browser.native_bridge().queue_command_cancellable(cmd, Duration::from_millis(timeout_ms), ctx.cancel.as_deref())
    } else if let Some((base_url, token)) = ctx.browser.effective_remote_native_browser_config() {
        if operation == "status" {
            match query_remote_native_browser_status(&base_url, token.as_deref()) {
                Ok(st) if st.get("connected").and_then(Value::as_bool) == Some(true) => Ok(st),
                Ok(_) => Err(attached_bridge_unavailable_error(None)),
                Err(e) => Err(attached_bridge_unavailable_error(Some(&e))),
            }
        } else {
            send_remote_native_browser_command(&base_url, token.as_deref(), operation, &cmd, Duration::from_millis(timeout_ms), ctx.cancel.as_deref())
        }
    } else {
        Err(attached_bridge_unavailable_error(None))
    };
    match bridge_result {
        Ok(v) => {
            let mut payload = v.get("result").filter(|r| r.is_object()).unwrap_or(&v).clone();
            if let Some(map) = payload.as_object_mut() { map.remove("page_html"); map.remove("screenshot_data_url"); }
            if let Some(elements) = payload["interactive_elements"].as_array_mut() {
                for el in elements { if str_or(el, "type", "").eq_ignore_ascii_case("password") { el["text"] = json!(""); } }
            }
            let mut res = cdp_payload_result(payload.clone(), "browser_action_failed", "attached browser action failed", format!("Attached browser {action} completed"));
            if !res.is_error && action == "screenshot" {
                if let Some(err_msg) = payload.get("screenshot_error").filter(|e| !e.is_null()).map(|e| {
                    e.get("message").and_then(Value::as_str).or_else(|| e.as_str()).unwrap_or("attached browser screenshot failed").to_string()
                }) {
                    res = ToolExecutionResult::err_structured("browser_screenshot_error", err_msg, Some(payload));
                } else {
                    let decoded = ["image_base64", "data", "screenshot_data_url"].iter()
                        .find_map(|k| v.get("result").and_then(|r| r.get(*k)).or_else(|| v.get(*k)).and_then(Value::as_str))
                        .map(|s| s.split_once(";base64,").map_or(s, |(_, b)| b).trim()).filter(|s| !s.is_empty())
                        .and_then(|b64| B64.decode(b64).ok().filter(|b| !b.is_empty()).map(|b| (b64, b)));
                    res = match decoded {
                        Some((b64, bytes)) => res.with_media(vec![png_attachment("attached_browser_screenshot.png", &bytes, Some(b64))]),
                        None => ToolExecutionResult::err_structured("browser_screenshot_error", "attached browser screenshot returned empty or invalid PNG data", Some(payload)),
                    };
                }
            }
            res
        }
        Err(e) => ToolExecutionResult::err_structured("attached_browser_error", e, None),
    }
}

pub struct BrowserTool;

impl ToolHandler for BrowserTool {
    fn spec(&self) -> ToolSpec {
        let actions: Vec<_> = ["start", "status"].into_iter()
            .chain(MANAGED_CDP_ACTIONS.iter().copied())
            .chain(BROWSER_SESSION_ACTIONS.iter().copied()).chain(["stop"]).collect();
        let mut props = json!({
            "action": {"type":"string", "enum":actions},
            "target": {"type":"string", "enum":["managed","attached"], "description":"managed: isolated Chromium. attached: user's Chrome via Nola extension. Keep the requested target throughout."},
            "wait_until": {"type":"string", "enum":["load","domcontentloaded","none"]},
            "profile": {"type":"string", "description":"Persistent managed profile for start. Omit for disposable."},
            "button": {"type":"string", "enum":["left","right","middle"]},
            "text": {"type":"string", "description":"Text for type_text, wait_for or console_logs"},
            "clear": {"type":"boolean", "description":"Clear input before typing or clear logs after reading"},
            "tab_index": {"type":"integer", "description":"Zero-based index for switch_page"},
            "paths": {"type":"array", "items":{"type":"string"}, "description":"Workspace files for upload_file"},
            "delta_y": {"type":"integer", "description":"Scroll pixels (+down). Use selector or x/y for panels, then snapshot."},
            "modifiers": {"type":"array", "items":{"type":"string"}},
            "level": {"type":"string", "enum":["error","warn","log","exception"]},
            "color_scheme": {"type":"string", "enum":["dark","light","no-preference"]},
            "group_color": {"type":"string", "enum":["grey","blue","red","yellow","green","pink","purple","cyan","orange"]}
        });
        for (kind, names) in [
            ("string", "url description ref selector url_substring url_contains target_id source_ref target_ref source_selector target_selector value label path prompt_text expression key filter method resource_type request_id group_title"),
            ("number", "x y device_scale_factor"),
            ("integer", "click_count delta_x limit min_status width height duration_ms timeout_ms"),
            ("boolean", "submit annotate full_page checked accept failed_only hidden network_idle mobile reset headless group"),
        ] {
            for name in names.split_ascii_whitespace() { props[name] = json!({"type":kind}); }
        }
        ToolSpec {
            schema: ToolSchema {
                name: "browser".into(),
                description: "Control a real browser ONLY when JavaScript rendering, interactive UI actions, screenshots, or signed-in pages are required; do NOT launch browser for static public pages, articles, paper lists, or link extraction that web_fetch (which preserves Markdown links) or web_search can handle. Start with navigate(url), then snapshot for visible text and links. Managed: prefer snapshot ref (e1 etc.) for interactions. Attached: tabs, switch_page, snapshot then CSS selector or x/y, never managed refs. Omitted target prefers connected Chrome unless managed is running. Prefer snapshot over eval. Use press_key for chords, type_text with submit for Enter, screenshot with annotate for numbered targets. Stop and explain if the requested target is unavailable.".into(),
                parameters: json!({"type":"object", "properties":props, "required":["action"]}),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Browser,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action = str_or(&args, "action", "status");
        let browser = ctx.browser.for_conversation(&ctx.session_id);
        let target = if let Some(explicit) = args.get("target").and_then(Value::as_str) { explicit }
            else if matches!(action, "start" | "stop") || browser.is_running() || trimmed_str(&args, "ref").is_some() { "managed" }
            else if ctx.browser.is_attached_connected() { "attached" }
            else { "managed" };

        if action == "navigate" {
            let Some(u) = args.get("url").and_then(Value::as_str) else {
                return ToolExecutionResult::err_structured("missing_param", "browser navigate requires 'url'", None);
            };
            if let Err(e) = validate_browser_url(u, ctx.network_allowed, ctx.cancel.as_deref()) {
                return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
            }
        } else if action == "new_tab" {
            if let Some(u) = trimmed_str(&args, "url").filter(|&s| s != "about:blank") {
                if let Err(e) = validate_browser_url(u, ctx.network_allowed, ctx.cancel.as_deref()) {
                    return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
                }
            }
        }
        if !matches!(target, "managed" | "attached") {
            return ToolExecutionResult::err_structured("invalid_param", "unknown browser target", None);
        }
        if target == "attached" { return execute_attached_browser(ctx, action, &args); }

        if action == "tabs" && !browser.is_running() {
            return ToolExecutionResult::ok_structured(json!({"count": 0, "active_target_id": null, "tabs": []}), "Listed 0 browser tab(s)");
        }
        if !matches!(action, "status" | "stop" | "tabs" | "close_tab" | "switch_page") && (action == "start" || !browser.is_running()) {
            match browser.start(default_managed_headless(&args), trimmed_str(&args, "profile"), ctx.network_allowed) {
                Ok(v) if action == "start" => return ToolExecutionResult::ok_structured(v, "Started managed Chromium CDP session"),
                Ok(_) => {}
                Err(e) => return ToolExecutionResult::err_structured("browser_start_error", e, None),
            }
        }

        match action {
            "status" => ToolExecutionResult::ok_structured(ctx.browser.status(&browser), "Checked browser automation status"),
            "stop" => ToolExecutionResult::ok_structured(browser.stop(), "Stopped managed browser"),
            "tabs" => match browser.list_tabs() {
                Ok(tabs) => {
                    let count = tabs.len();
                    let compact_tabs: Vec<Value> = tabs.iter().take(50).enumerate().map(|(idx, t)| {
                        let (url_s, _) = truncate_utf8_bytes(str_or(t, "url", ""), 256);
                        let (title_s, _) = truncate_utf8_bytes(str_or(t, "title", ""), 160);
                        json!({
                            "index": idx,
                            "id": str_or(t, "id", ""),
                            "title": title_s,
                            "url": url_s,
                        })
                    }).collect();
                    ToolExecutionResult::ok_structured(json!({"count": count, "active_target_id": browser.active_target_id(), "tabs": compact_tabs}), format!("Listed {count} browser tab(s)"))
                }
                Err(e) => ToolExecutionResult::err_structured("browser_error", e, None),
            },
            "new_tab" => match browser.new_tab(trimmed_str(&args, "url").unwrap_or("about:blank"), ctx.cancel.as_deref()) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Opened new browser tab"),
                Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
            },
            "close_tab" => match browser.close_tab(args.get("target_id").and_then(Value::as_str), ctx.cancel.as_deref()) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Closed browser tab"),
                Err(e) => ToolExecutionResult::err_structured("browser_tab_error", e, None),
            },
            "switch_page" => match browser.switch_page(&args) {
                Ok(v) => ToolExecutionResult::ok_structured(v, "Switched active browser page"),
                Err(e) => ToolExecutionResult::err_structured("browser_switch_error", e, None),
            },
            a if MANAGED_CDP_ACTIONS.contains(&a) => {
                if action == "press_key" && args.get("key").and_then(Value::as_str).is_none_or(str::is_empty) {
                    return ToolExecutionResult::err_structured("missing_param", "browser press_key requires non-empty 'key'", None);
                }
                match browser.execute_cdp_action(action, &args, &ctx.workspace_root, None, ctx.cancel.as_deref()) {
                    Ok(v) => {
                        if let Some(landed) = v.get("url").and_then(Value::as_str).filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
                            if let Err(e) = validate_browser_url(landed, ctx.network_allowed, ctx.cancel.as_deref()) {
                                let _ = browser.execute_cdp_action("navigate", &json!({"url": "about:blank", "wait_until": "none"}), &ctx.workspace_root, None, ctx.cancel.as_deref());
                                return ToolExecutionResult::err_structured("browser_url_blocked", e, None);
                            }
                        }
                        cdp_payload_result(v, "browser_action_failed", "browser action failed", format!("Browser {action} completed"))
                    }
                    Err(e) => ToolExecutionResult::err_structured("browser_action_error", e, None),
                }
            }
            "screenshot" => {
                let out_path = std::env::temp_dir().join(format!("nola-browser-shot-{}.png", new_id()));
                let res = match browser.execute_cdp_action("screenshot", &args, &ctx.workspace_root, Some(&out_path), ctx.cancel.as_deref()) {
                    Ok(v) => {
                        let out = cdp_payload_result(v, "browser_screenshot_error", "browser screenshot failed", "Captured browser screenshot");
                        if out.is_error { out } else {
                            out.with_media(fs::read(&out_path).ok().map(|b| vec![png_attachment("browser_screenshot.png", &b, None)]).unwrap_or_default())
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
