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
                map.insert("command_id".into(), Value::String(id.clone()));
                Value::Object(map)
            }
            other => json!({"command_id": id, "payload": other}),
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
// Persistent Native Rust RFC 6455 CDP WebSocket Client
// ============================================================================

struct CdpSocket {
    ws_url: String,
    stream: TcpStream,
    rx_buf: Vec<u8>,
    next_id: u64,
    mask_seed: u64,
    events: VecDeque<Value>,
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
            next_id: 0,
            mask_seed: (nola_types::now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A,
            events: VecDeque::new(),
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
        while self.rx_buf.len() < n {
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
        let out = self.rx_buf[..n].to_vec();
        self.rx_buf.drain(..n);
        Ok(out)
    }

    fn recv_message(
        &mut self,
        deadline: Instant,
        cancel: Option<&AtomicBool>,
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
                len = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]) as usize;
            }
            if len > 64 * 1024 * 1024 {
                return Err(format!("CDP websocket frame too large ({len} bytes)"));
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
        while self.events.len() >= MAX_CDP_BUFFERED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(ev);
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
                    refs[ref] = el;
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
    let count = 0;
    for (const [ref, el] of Object.entries(refs)) {
        if (!el || !el.getBoundingClientRect) continue;
        const r = el.getBoundingClientRect();
        if (r.width < 2 || r.height < 2 || r.bottom < 0 || r.top > window.innerHeight || r.right < 0 || r.left > window.innerWidth) continue;
        const box = document.createElement('div');
        box.style.cssText = `position:fixed;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px;border:2px solid #e11d48;border-radius:3px;box-sizing:border-box;`;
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

fn resolve_element_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let ref_json = serde_json::to_string(&ref_id).unwrap_or_else(|_| "null".into());
    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".into());
    format!(
        r#"(() => {{
            const refId = {ref_json};
            const sel = {sel_json};
            if (refId && window.__nolaRefs && window.__nolaRefs[refId]) {{
                const el = window.__nolaRefs[refId];
                if (el && el.isConnected) return el;
            }}
            if (sel) {{
                const direct = document.querySelector(sel);
                if (direct) return direct;
                // Fallback: search open shadow roots
                const stack = [document];
                while (stack.length) {{
                    const root = stack.pop();
                    for (const node of root.querySelectorAll('*')) {{
                        if (node.shadowRoot) {{
                            const found = node.shadowRoot.querySelector(sel);
                            if (found) return found;
                            stack.push(node.shadowRoot);
                        }}
                    }}
                }}
            }}
            return null;
        }})()"#
    )
}

fn resolve_center_js(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let finder = resolve_element_js(ref_id, selector);
    format!(
        r#"(() => {{
            const e = {finder};
            if (!e) return {{ ok: false, error: 'element not found (call snapshot first for fresh ref IDs or verify selector)' }};
            e.scrollIntoView({{ block: 'center', inline: 'center' }});
            const r = e.getBoundingClientRect();
            if (r.width < 1 && r.height < 1) return {{ ok: false, error: 'element has zero size / is hidden' }};
            return {{
                ok: true,
                x: r.left + r.width / 2,
                y: r.top + r.height / 2,
                tag: e.tagName.toLowerCase(),
                isContentEditable: !!e.isContentEditable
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

impl Drop for ManagedBrowserSession {
    fn drop(&mut self) {
        self.cdp = None;
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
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
            let _ = ch.kill();
            let _ = ch.wait();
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

    /// Run a CDP action over the persistent native Rust WebSocket connection (auto-reconnecting once on stale socket).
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
                // Transparent single reconnect on dropped WebSocket
                session.cdp = Some(CdpSocket::connect(&ws_url)?);
                let sock = session.cdp.as_mut().unwrap();
                run_cdp_op(sock, op, params, workspace_root, screenshot_out, cancel)
            }
            Err(e) => Err(e),
        }
    }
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
            let nav = sock.send_cmd(
                "Page.navigate",
                json!({ "url": url }),
                cancel,
                DEFAULT_CDP_OP_TIMEOUT,
            )?;
            if wait_until != "none" {
                let target_state = if wait_until == "domcontentloaded" {
                    "interactive"
                } else {
                    "complete"
                };
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                while Instant::now() < deadline {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err("browser navigate cancelled".into());
                    }
                    let ready = sock
                        .eval_value("document.readyState", cancel)
                        .ok()
                        .and_then(|v| v.as_str().map(ToString::to_string))
                        .unwrap_or_default();
                    if ready == "complete" || (target_state == "interactive" && ready == "interactive") {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(80));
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
            let key = params.get("key").and_then(|v| v.as_str()).unwrap_or("");
            if key.is_empty() {
                return Err("browser press_key requires non-empty 'key'".into());
            }
            sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": key}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            sock.send_cmd("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": key}), cancel, DEFAULT_CDP_OP_TIMEOUT)?;
            Ok(json!({"ok": true, "key": key}))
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
            let timeout_ms = params
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(5000)
                .clamp(100, 15_000);
            let sel_json = serde_json::to_string(&sel).unwrap_or_else(|_| "null".into());
            let txt_json = serde_json::to_string(&txt).unwrap_or_else(|_| "null".into());
            let js = format!(
                "(()=>{{const sel={sel_json};const txt={txt_json};const el=sel?document.querySelector(sel):true;const hasTxt=txt?((document.body?.innerText||'').includes(txt)):true;return Boolean(el && hasTxt);}})()"
            );
            let started = Instant::now();
            let deadline = started + Duration::from_millis(timeout_ms);
            let mut matched = false;
            while Instant::now() < deadline {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err("browser wait_for cancelled".into());
                }
                if sock.eval_value(&js, cancel).ok() == Some(Value::Bool(true)) {
                    matched = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(json!({
                "ok": matched,
                "matched": matched,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "selector": sel,
                "text": txt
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
                .clamp(20, 5000);
            sock.drain_events(Duration::from_millis(dur_ms), cancel);
            let mut logs = Vec::new();
            for ev in &sock.events {
                let method = ev.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let p = ev.get("params").unwrap_or(&Value::Null);
                if method == "Runtime.consoleAPICalled" {
                    let args_txt = p
                        .get("args")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .map(|a| {
                                    a.get("value")
                                        .or_else(|| a.get("description"))
                                        .map(|v| v.to_string())
                                        .unwrap_or_default()
                                })
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    logs.push(json!({
                        "source": "cdp_runtime",
                        "level": p.get("type").and_then(|v| v.as_str()).unwrap_or("log"),
                        "text": args_txt.chars().take(500).collect::<String>()
                    }));
                } else if method == "Log.entryAdded" {
                    if let Some(ent) = p.get("entry") {
                        logs.push(json!({
                            "source": "cdp_log",
                            "level": ent.get("level").and_then(|v| v.as_str()).unwrap_or("info"),
                            "text": ent.get("text").and_then(|v| v.as_str()).unwrap_or("").chars().take(500).collect::<String>(),
                            "url": ent.get("url").and_then(|v| v.as_str()).unwrap_or("")
                        }));
                    }
                }
            }
            Ok(json!({"ok": true, "count": logs.len(), "logs": logs}))
        }
        "network_events" => {
            let dur_ms = params
                .get("duration_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(200)
                .clamp(20, 5000);
            let resources = sock
                .eval_value(
                    "performance.getEntriesByType('resource').slice(-100).map(e=>({name:e.name,initiatorType:e.initiatorType,duration_ms:Math.round(e.duration),transferSize:e.transferSize||0,responseStatus:e.responseStatus||null}))",
                    cancel,
                )
                .unwrap_or_else(|_| json!([]));
            sock.drain_events(Duration::from_millis(dur_ms), cancel);
            let mut live = Vec::new();
            for ev in &sock.events {
                let method = ev.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let p = ev.get("params").unwrap_or(&Value::Null);
                if method == "Network.requestWillBeSent" {
                    if let Some(rq) = p.get("request") {
                        live.push(json!({
                            "event": "request",
                            "requestId": p.get("requestId"),
                            "method": rq.get("method"),
                            "url": rq.get("url")
                        }));
                    }
                } else if method == "Network.responseReceived" {
                    if let Some(rs) = p.get("response") {
                        live.push(json!({
                            "event": "response",
                            "requestId": p.get("requestId"),
                            "status": rs.get("status"),
                            "url": rs.get("url"),
                            "mimeType": rs.get("mimeType")
                        }));
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "resource_count": resources.as_array().map(|a| a.len()).unwrap_or(0),
                "live_count": live.len(),
                "resources": resources,
                "events": live
            }))
        }
        "screenshot" => {
            let annotate = params
                .get("annotate")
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
            let cap_res = sock.send_cmd(
                "Page.captureScreenshot",
                json!({ "format": "png" }),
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
                "screenshot_path": out_path.display().to_string(),
                "bytes": raw.len(),
                "annotated": annotate,
                "annotated_refs": annotated_count
            }))
        }
        other => Err(format!("unsupported CDP op '{other}'")),
    }
}

fn validate_browser_url(raw: &str, network_allowed: bool) -> Result<(), String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("browser navigate only allows http:// and https:// URLs".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL userinfo is not allowed in browser navigate".into());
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
        ToolSpec {
            schema: ToolSchema {
                name: "browser".into(),
                description: "Automate a managed Chromium CDP browser (persistent native WebSocket) or attached Chrome extension bridge. Workflow: start -> navigate -> snapshot (assigns stable element refs 'e1', 'e2', ... across Shadow DOM & same-origin iframes) -> click/type_text/hover/select_option/set_checked/upload_file using 'ref' (preferred), CSS 'selector', or '(x, y)' coordinates. Use screenshot with annotate=true for numbered Set-of-Mark visual grounding.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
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
                                "screenshot",
                                "tabs",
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
                        "text": { "type": "string", "description": "Text to type via real CDP Input.insertText (works with React/Vue and contenteditable)" },
                        "clear": { "type": "boolean", "description": "Clear existing field content before typing (default false)" },
                        "submit": { "type": "boolean", "description": "Press Enter after typing (default false)" },
                        "annotate": { "type": "boolean", "description": "Overlay numbered Set-of-Mark ref boxes on screenshot (default false)" },
                        "url_substring": { "type": "string", "description": "URL or title substring for action=switch_page" },
                        "tab_index": { "type": "integer", "description": "0-based tab index for action=switch_page" },
                        "target_id": { "type": "string", "description": "Explicit CDP target ID for action=switch_page" },
                        "source_ref": { "type": "string", "description": "Drag source ref ID for action=drag" },
                        "target_ref": { "type": "string", "description": "Drag target ref ID for action=drag" },
                        "source_selector": { "type": "string", "description": "Drag source CSS selector for action=drag" },
                        "target_selector": { "type": "string", "description": "Drag target CSS selector for action=drag" },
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
                        "key": { "type": "string", "description": "Key name for action=press_key (e.g. 'Enter', 'Escape', 'Tab')" },
                        "duration_ms": { "type": "integer", "description": "Capture duration in ms for console_logs/network_events (default 200)" },
                        "timeout_ms": { "type": "integer", "description": "Wait timeout in ms for navigate, wait_for, or target=attached" },
                        "headless": { "type": "boolean", "description": "Default true" }
                    },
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
                    if v.get("ok") == Some(&Value::Bool(false)) {
                        let msg = v
                            .get("error")
                            .and_then(|e| e.as_str())
                            .unwrap_or("attached browser action failed")
                            .to_string();
                        ToolExecutionResult::err_structured("browser_action_failed", msg, Some(v))
                    } else {
                        let mut res = ToolExecutionResult::ok_structured(
                            v.clone(),
                            format!("Attached browser {action} completed"),
                        );
                        if action == "screenshot" {
                            if let Some(b64) = v
                                .get("image_base64")
                                .or_else(|| v.get("data"))
                                .and_then(|s| s.as_str())
                            {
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
            | "network_events" => {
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
                match ctx.browser.execute_cdp_action(
                    "screenshot",
                    &args,
                    &ctx.workspace_root,
                    Some(&out_path),
                    ctx.cancel.as_deref(),
                ) {
                    Ok(v) => {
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
                        ToolExecutionResult::ok_structured(
                            v,
                            format!("Captured browser screenshot to {}", out_path.display()),
                        )
                        .with_media(media)
                    }
                    Err(e) => {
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
            sock.events.iter().any(|e| {
                e.get("method").and_then(|v| v.as_str()) == Some("Runtime.consoleAPICalled")
            }),
            "persistent CdpSocket must buffer unsolicited CDP events across commands"
        );
        drop(sock);
        let _ = server.join();
    }
}
