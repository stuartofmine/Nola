// SPDX-License-Identifier: AGPL-3.0-only
//! Unified Core-owned Paired/Remote Host HTTP + SSE client, LAN host discovery bridge,
//! and Automation recurrence planner for Apple (FFI) and Android (JNI).
//!
//! Consolidates remote host request auth/error normalization, incremental SSE frame
//! parsing with `Last-Event-ID` reconnect, UDP LAN discovery, and 5-field cron/recurrence
//! scheduling into a single Rust Core implementation shared by all platforms.

use crate::json_args::JsonValueExt;
use std::collections::BTreeMap;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::Method;
use serde_json::{json, Value};

use crate::lan_discovery;
use crate::model_catalog::classify_provider_error_json;

/// Validate and combine `base_url` + `path` + optional query parameters safely.
pub fn build_remote_host_url(
    base_url: &str,
    path: &str,
    query: Option<&serde_json::Map<String, Value>>,
) -> Result<url::Url, String> {
    let trimmed_base = base_url.trim().trim_end_matches('/');
    if trimmed_base.is_empty() {
        return Err("missing non-empty 'base_url'".into());
    }
    let mut parsed_base = url::Url::parse(trimmed_base)
        .map_err(|e| format!("invalid base_url '{trimmed_base}': {e}"))?;
    if !matches!(parsed_base.scheme(), "http" | "https") {
        return Err(format!(
            "unsupported scheme '{}' (expected http or https)",
            parsed_base.scheme()
        ));
    }
    if parsed_base.host_str().is_none() {
        return Err("base_url must include a host".into());
    }
    let trimmed_path = path.trim();
    if !trimmed_path.is_empty() {
        let joined = if trimmed_path.starts_with('/') {
            format!("{trimmed_base}{trimmed_path}")
        } else {
            format!("{trimmed_base}/{trimmed_path}")
        };
        parsed_base = url::Url::parse(&joined)
            .map_err(|e| format!("invalid remote host path '{trimmed_path}': {e}"))?;
    }
    if let Some(qmap) = query {
        let mut pairs = parsed_base.query_pairs_mut();
        for (k, v) in qmap {
            let val_str = match v {
                Value::Null => continue,
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            pairs.append_pair(k, &val_str);
        }
    }
    Ok(parsed_base)
}

fn build_headers(req: &Value, is_sse: bool) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if is_sse {
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    } else {
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    }
    if let Some(token) = req.str_non_empty(&["access_token", "bearer_token", "token"])
    {
        if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(AUTHORIZATION, hv);
        }
    }
    if let Some(last_id) = req.str_non_empty(&["last_event_id"])
    {
        if let Ok(hv) = HeaderValue::from_str(last_id) {
            headers.insert(HeaderName::from_static("last-event-id"), hv);
        }
    }
    if let Some(custom) = req.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in custom {
            let Some(val_str) = v.as_str() else { continue };
            if let (Ok(name), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(val_str),
            ) {
                headers.insert(name, hv);
            }
        }
    }
    headers
}

fn build_http_client(timeout_secs: u64, allow_redirects: bool) -> Result<Client, String> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(timeout_secs));
    if !allow_redirects {
        // Never leak Bearer tokens across cross-origin redirects by default.
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    builder
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))
}

/// Execute a single authenticated JSON/HTTP request against a Paired/Remote Nola Host.
pub fn remote_host_request_json(req: &Value) -> Value {
    let Some(obj) = req.as_object() else {
        return json!({
            "ok": false,
            "status": 0,
            "error": "remote host request must be a JSON object",
            "canonical_error": classify_provider_error_json(None, "invalid request JSON", None),
        });
    };
    let base_url = obj.str_or(&["base_url", "origin"], "");
    let path = obj.str_or(&["path"], "");
    let query = obj.get("query").and_then(|v| v.as_object());
    let url = match build_remote_host_url(base_url, path, query) {
        Ok(u) => u,
        Err(err) => {
            return json!({
                "ok": false,
                "status": 0,
                "error": err,
                "canonical_error": classify_provider_error_json(None, &err, Some("invalid_url")),
            });
        }
    };

    let method_str = obj.str_or(&["method"], "GET")
        .trim()
        .to_ascii_uppercase();
    let method = match Method::from_bytes(method_str.as_bytes()) {
        Ok(m) => m,
        Err(_) => {
            let err = format!("invalid HTTP method '{method_str}'");
            return json!({
                "ok": false,
                "status": 0,
                "error": err,
                "canonical_error": classify_provider_error_json(None, &err, Some("invalid_method")),
            });
        }
    };

    let timeout_secs = obj.u64_any(&["timeout_secs"])
        .unwrap_or(30)
        .clamp(2, 300);
    let allow_redirects = obj.bool_any(&["allow_redirects"])
        .unwrap_or(false);
    let client = match build_http_client(timeout_secs, allow_redirects) {
        Ok(c) => c,
        Err(err) => {
            return json!({
                "ok": false,
                "status": 0,
                "error": err,
                "canonical_error": classify_provider_error_json(None, &err, None),
            });
        }
    };

    let mut headers = build_headers(req, false);
    let mut builder = client.request(method, url);
    if let Some(body) = obj.get("body") {
        if !body.is_null() {
            if let Some(raw_str) = body.as_str() {
                builder = builder.body(raw_str.to_string());
            } else {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                builder = builder.body(body.to_string());
            }
        }
    }
    builder = builder.headers(headers);

    match builder.send() {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let ok = resp.status().is_success();
            let mut resp_headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                if let Ok(val) = v.to_str() {
                    resp_headers.insert(k.as_str().to_ascii_lowercase(), val.to_string());
                }
            }
            let text = resp.text().unwrap_or_default();
            let parsed_json = serde_json::from_str::<Value>(&text).ok();
            let canonical_error = if ok {
                Value::Null
            } else {
                classify_provider_error_json(Some(status), &text, None)
            };
            let mut out = json!({
                "ok": ok,
                "status": status,
                "headers": resp_headers,
                "body": parsed_json.clone().unwrap_or(Value::Null),
                "canonical_error": canonical_error,
            });
            if parsed_json.is_none() && !text.is_empty() {
                out["raw_text"] = Value::String(text);
            }
            out
        }
        Err(err) => {
            let msg = err.to_string();
            let code = if err.is_timeout() {
                Some("timeout")
            } else if err.is_connect() {
                Some("connection_failed")
            } else {
                None
            };
            json!({
                "ok": false,
                "status": 0,
                "error": msg,
                "canonical_error": classify_provider_error_json(None, &msg, code),
            })
        }
    }
}

/// Opaque handle for a Core-owned Remote/Paired Host SSE streaming subscription.
pub struct CoreRemoteHostStream {
    rx: mpsc::Receiver<Value>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl CoreRemoteHostStream {
    /// Start streaming SSE events from a Paired/Remote Nola Host endpoint.
    pub fn start(req_json: &Value) -> Result<Self, String> {
        let obj = req_json
            .as_object()
            .ok_or_else(|| "remote host stream request must be a JSON object".to_string())?;
        let base_url = obj.str_or(&["base_url", "origin"], "");
        let path = obj.str_or(&["path"], "");
        let query = obj.get("query").and_then(|v| v.as_object());
        let url = build_remote_host_url(base_url, path, query)?;
        let method_str = obj.str_or(&["method"], "GET")
            .trim()
            .to_ascii_uppercase();
        let method = Method::from_bytes(method_str.as_bytes())
            .map_err(|_| format!("invalid HTTP method '{method_str}'"))?;
        let headers = build_headers(req_json, true);
        let body = obj.get("body").cloned().filter(|v| !v.is_null());
        let auto_reconnect = obj.bool_any(&["auto_reconnect"])
            .unwrap_or(false);
        let max_reconnects = obj.u64_any(&["max_reconnects"])
            .unwrap_or(5)
            .min(50) as u32;
        let last_event_id = obj.str_non_empty(&["last_event_id"])
            .map(ToString::to_string);

        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::sync_channel::<Value>(4);

        let worker = std::thread::Builder::new()
            .name("nola-remote-host-sse".into())
            .spawn(move || {
                run_sse_worker(
                    url,
                    method,
                    headers,
                    body,
                    auto_reconnect,
                    max_reconnects,
                    last_event_id,
                    worker_cancel,
                    tx,
                );
            })
            .map_err(|e| format!("failed to spawn remote host SSE worker: {e}"))?;

        Ok(Self {
            rx,
            cancel,
            worker: Some(worker),
        })
    }

    /// Poll the next normalized SSE event JSON, blocking up to `wait_ms`.
    pub fn poll(&self, wait_ms: u32) -> Value {
        let timeout = Duration::from_millis(u64::from(wait_ms).min(30_000));
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => {
                if let Some(worker) = &self.worker { worker.thread().unpark(); }
                ev
            },
            Err(mpsc::RecvTimeoutError::Timeout) => json!({"kind": "idle"}),
            Err(mpsc::RecvTimeoutError::Disconnected) => json!({"kind": "eof"}),
        }
    }

    /// Cooperatively cancel the SSE stream.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = &self.worker { worker.thread().unpark(); }
    }
}

impl Drop for CoreRemoteHostStream {
    fn drop(&mut self) {
        self.cancel();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_sse_worker(
    url: url::Url,
    method: Method,
    base_headers: HeaderMap,
    body: Option<Value>,
    auto_reconnect: bool,
    max_reconnects: u32,
    mut last_event_id: Option<String>,
    cancel: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Value>,
) {
    // Pause a producer when the native consumer falls behind. A blocking
    // send here would deadlock drop/join if the UI closed with a full queue.
    let send = |mut value: Value| loop {
        match tx.try_send(value) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(item)) if !cancel.load(Ordering::Acquire) => {
                value = item;
                std::thread::park_timeout(Duration::from_millis(50));
            }
            Err(_) => return false,
        }
    };
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("failed to create SSE HTTP client: {e}");
            let _ = send(json!({
                "kind": "error",
                "status": 0,
                "error": msg,
                "canonical_error": classify_provider_error_json(None, &msg, None),
                "cancelled": false,
            }));
            return;
        }
    };

    let mut attempt: u32 = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = send(json!({
                "kind": "completed",
                "last_event_id": last_event_id,
                "cancelled": true,
            }));
            return;
        }

        let mut headers = base_headers.clone();
        if let Some(ref lid) = last_event_id {
            if let Ok(hv) = HeaderValue::from_str(lid) {
                headers.insert(HeaderName::from_static("last-event-id"), hv);
            }
        }
        let mut req_builder = client.request(method.clone(), url.clone());
        if let Some(ref b) = body {
            if let Some(s) = b.as_str() {
                let trimmed = s.trim_start();
                if !headers.contains_key(CONTENT_TYPE)
                    && (trimmed.starts_with('{')
                        || trimmed.starts_with('[')
                        || method == Method::POST)
                {
                    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                }
                req_builder = req_builder.body(s.to_string());
            } else {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                req_builder = req_builder.body(b.to_string());
            }
        }
        req_builder = req_builder.headers(headers);

        match nola_llm::open_cancellable_response(
            req_builder, &cancel, Duration::from_secs(60), Duration::from_secs(45),
        ) {
            Ok((code, mut response)) => {
                let status = code.as_u16();
                if !code.is_success() {
                    let mut bytes = Vec::new();
                    let _ = response.take(64 * 1024).read_to_end(&mut bytes);
                    let err_body = String::from_utf8_lossy(&bytes).into_owned();
                    let canon = classify_provider_error_json(Some(status), &err_body, None);
                    let _ = send(json!({
                        "kind": "error",
                        "status": status,
                        "error": if err_body.is_empty() { format!("HTTP {status}") } else { err_body },
                        "canonical_error": canon,
                        "cancelled": false,
                    }));
                    return;
                }

                if !send(json!({"kind":"connected", "status":status})) { return; }
                let mut reader = nola_llm::SseReader::new(&mut response)
                    .with_cancel(Some(Arc::clone(&cancel)))
                    .with_host_fields();
                let stream_err = loop {
                    match reader.next_event() {
                        Ok(Some(frame)) => {
                            attempt = 0;
                            if frame.event.as_deref() == Some("keepalive") && frame.data.is_empty() {
                                if !send(json!({"kind": "keepalive"})) { return; }
                                continue;
                            }
                            let id = reader.take_event_id();
                            if let Some(value) = &id { last_event_id = Some(value.clone()); }
                            let done = frame.data == "[DONE]";
                            let mut event = json!({
                                "kind": "sse_event", "event": frame.event.as_deref().unwrap_or("message"),
                                "id": id,
                            });
                            event["data"] = serde_json::from_str(&frame.data)
                                .unwrap_or_else(|_| Value::String(frame.data.clone()));
                            event["raw_data"] = Value::String(frame.data);
                            if !send(event) { return; }
                            if done { break None; }
                        }
                        Ok(None) => break None,
                        Err(error) => break Some(error.to_string()),
                    }
                };
                let server_retry_ms = reader.retry_ms();

                if cancel.load(Ordering::Acquire) {
                    let _ = send(json!({
                        "kind": "completed",
                        "last_event_id": last_event_id,
                        "cancelled": true,
                    }));
                    return;
                }

                if let Some(err_msg) = stream_err {
                    if auto_reconnect && attempt < max_reconnects {
                        attempt += 1;
                        let delay_ms = server_retry_ms
                            .unwrap_or_else(|| (500u64 << attempt.min(5)).min(15_000));
                        let _ = send(json!({
                            "kind": "reconnecting",
                            "attempt": attempt,
                            "delay_ms": delay_ms,
                            "reason": err_msg,
                            "last_event_id": last_event_id,
                        }));
                        sleep_cancellable(delay_ms, &cancel);
                        continue;
                    }
                    let _ = send(json!({
                        "kind": "error",
                        "status": 0,
                        "error": err_msg,
                        "canonical_error": classify_provider_error_json(None, &err_msg, Some("stream_disconnected")),
                        "cancelled": false,
                    }));
                    return;
                }

                // Clean EOF from server.
                let _ = send(json!({
                    "kind": "completed",
                    "last_event_id": last_event_id,
                    "cancelled": false,
                }));
                return;
            }
            Err(err) => {
                if cancel.load(Ordering::Acquire) {
                    let _ = send(json!({"kind":"completed", "last_event_id":last_event_id, "cancelled":true}));
                    return;
                }
                let msg = err.to_string();
                if auto_reconnect && attempt < max_reconnects && !cancel.load(Ordering::Acquire) {
                    attempt += 1;
                    let delay_ms = (500u64 << attempt.min(5)).min(15_000);
                    let _ = send(json!({
                        "kind": "reconnecting",
                        "attempt": attempt,
                        "delay_ms": delay_ms,
                        "reason": msg,
                        "last_event_id": last_event_id,
                    }));
                    sleep_cancellable(delay_ms, &cancel);
                    continue;
                }
                let _ = send(json!({
                    "kind": "error",
                    "status": 0,
                    "error": msg,
                    "canonical_error": classify_provider_error_json(None, &msg, Some("connection_failed")),
                    "cancelled": cancel.load(Ordering::Acquire),
                }));
                return;
            }
        }
    }
}

fn sleep_cancellable(delay_ms: u64, cancel: &AtomicBool) {
    let mut remaining = delay_ms;
    while remaining > 0 && !cancel.load(Ordering::Acquire) {
        let step = remaining.min(50);
        std::thread::sleep(Duration::from_millis(step));
        remaining = remaining.saturating_sub(step);
    }
}

/// Core-owned LAN host discovery wrapper reusing `crate::lan_discovery`.
/// Input JSON: `{"timeout_ms": 800, "target_addr": null}`.
pub fn lan_discover_json(req: &Value) -> Value {
    let timeout_ms = req.u64_any(&["timeout_ms"])
        .unwrap_or(800)
        .clamp(50, 5_000);
    let hosts = if let Some(target_str) = req.str_non_empty(&["target_addr"])
    {
        match target_str.parse::<SocketAddr>() {
            Ok(addr) => lan_discovery::discover_lan_hosts_on_port(addr, timeout_ms),
            Err(err) => {
                return json!({
                    "ok": false,
                    "error": format!("invalid target_addr '{target_str}': {err}"),
                    "hosts": [],
                    "count": 0,
                });
            }
        }
    } else {
        lan_discovery::discover_lan_hosts(timeout_ms)
    };
    json!({
        "ok": true,
        "count": hosts.len(),
        "hosts": hosts,
    })
}
