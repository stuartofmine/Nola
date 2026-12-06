// SPDX-License-Identifier: Apache-2.0
//! Unified Core-owned Paired/Remote Host HTTP + SSE client, LAN host discovery bridge,
//! and Automation recurrence planner for Apple (FFI) and Android (JNI).
//!
//! Consolidates remote host request auth/error normalization, incremental SSE frame
//! parsing with `Last-Event-ID` reconnect, UDP LAN discovery, and 5-field cron/recurrence
//! scheduling into a single Rust Core implementation shared by all platforms.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};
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
    if let Some(token) = req
        .get("access_token")
        .or_else(|| req.get("bearer_token"))
        .or_else(|| req.get("token"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(AUTHORIZATION, hv);
        }
    }
    if let Some(last_id) = req
        .get("last_event_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
    let base_url = obj
        .get("base_url")
        .or_else(|| obj.get("origin"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let path = obj.get("path").and_then(|v| v.as_str()).unwrap_or("");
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

    let method_str = obj
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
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

    let timeout_secs = obj
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(30)
        .clamp(2, 300);
    let allow_redirects = obj
        .get("allow_redirects")
        .and_then(|v| v.as_bool())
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
        let base_url = obj
            .get("base_url")
            .or_else(|| obj.get("origin"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let path = obj.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let query = obj.get("query").and_then(|v| v.as_object());
        let url = build_remote_host_url(base_url, path, query)?;
        let method_str = obj
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let method = Method::from_bytes(method_str.as_bytes())
            .map_err(|_| format!("invalid HTTP method '{method_str}'"))?;
        let headers = build_headers(req_json, true);
        let body = obj.get("body").cloned().filter(|v| !v.is_null());
        let auto_reconnect = obj
            .get("auto_reconnect")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let max_reconnects = obj
            .get("max_reconnects")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .min(50) as u32;
        let last_event_id = obj
            .get("last_event_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel::<Value>();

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
            Ok(ev) => ev,
            Err(mpsc::RecvTimeoutError::Timeout) => json!({"kind": "idle"}),
            Err(mpsc::RecvTimeoutError::Disconnected) => json!({"kind": "eof"}),
        }
    }

    /// Cooperatively cancel the SSE stream.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl Drop for CoreRemoteHostStream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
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
    tx: mpsc::Sender<Value>,
) {
    // Use no total timeout for long-lived SSE streams; rely on connect_timeout + cancel.
    let client = match Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("failed to create SSE HTTP client: {e}");
            let _ = tx.send(json!({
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
            let _ = tx.send(json!({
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
                req_builder = req_builder.body(s.to_string());
            } else {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                req_builder = req_builder.body(b.to_string());
            }
        }
        req_builder = req_builder.headers(headers);

        match req_builder.send() {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if !resp.status().is_success() {
                    let err_body = resp.text().unwrap_or_default();
                    let canon = classify_provider_error_json(Some(status), &err_body, None);
                    let _ = tx.send(json!({
                        "kind": "error",
                        "status": status,
                        "error": if err_body.is_empty() { format!("HTTP {status}") } else { err_body },
                        "canonical_error": canon,
                        "cancelled": false,
                    }));
                    return;
                }

                attempt = 0;
                let _ = tx.send(json!({
                    "kind": "connected",
                    "status": status,
                }));

                let mut reader = BufReader::new(resp);
                let mut line = String::new();
                let mut cur_event: Option<String> = None;
                let mut cur_id: Option<String> = None;
                let mut data_lines: Vec<String> = Vec::new();
                let mut server_retry_ms: Option<u64> = None;
                let mut stream_err: Option<String> = None;

                let flush_frame = |event_name: &mut Option<String>,
                                   event_id: &mut Option<String>,
                                   lines: &mut Vec<String>,
                                   last_id: &mut Option<String>| {
                    if lines.is_empty() && event_name.is_none() {
                        return;
                    }
                    let raw_data = lines.join("\n");
                    lines.clear();
                    let ev_type = event_name.take().unwrap_or_else(|| "message".into());
                    let id_val = event_id.take();
                    if let Some(ref id_s) = id_val {
                        *last_id = Some(id_s.clone());
                    }
                    let parsed_data = serde_json::from_str::<Value>(&raw_data)
                        .unwrap_or_else(|_| Value::String(raw_data.clone()));
                    let _ = tx.send(json!({
                        "kind": "sse_event",
                        "event": ev_type,
                        "id": id_val,
                        "data": parsed_data,
                        "raw_data": raw_data,
                    }));
                };

                loop {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            flush_frame(
                                &mut cur_event,
                                &mut cur_id,
                                &mut data_lines,
                                &mut last_event_id,
                            );
                            break;
                        }
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                            if trimmed.is_empty() {
                                flush_frame(
                                    &mut cur_event,
                                    &mut cur_id,
                                    &mut data_lines,
                                    &mut last_event_id,
                                );
                                continue;
                            }
                            if trimmed.starts_with(':') {
                                // SSE comment / keepalive heartbeat
                                continue;
                            }
                            let (field, value) = match trimmed.split_once(':') {
                                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                                None => (trimmed, ""),
                            };
                            match field {
                                "event" => cur_event = Some(value.to_string()),
                                "data" => data_lines.push(value.to_string()),
                                "id" => {
                                    if !value.contains('\0') {
                                        cur_id = Some(value.to_string());
                                    }
                                }
                                "retry" => {
                                    if let Ok(ms) = value.trim().parse::<u64>() {
                                        server_retry_ms = Some(ms.clamp(250, 30_000));
                                    }
                                }
                                _ => {}
                            }
                        }
                        Err(e) => {
                            stream_err = Some(e.to_string());
                            break;
                        }
                    }
                }

                if cancel.load(Ordering::Acquire) {
                    let _ = tx.send(json!({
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
                        let _ = tx.send(json!({
                            "kind": "reconnecting",
                            "attempt": attempt,
                            "delay_ms": delay_ms,
                            "reason": err_msg,
                            "last_event_id": last_event_id,
                        }));
                        sleep_cancellable(delay_ms, &cancel);
                        continue;
                    }
                    let _ = tx.send(json!({
                        "kind": "error",
                        "status": 0,
                        "error": err_msg,
                        "canonical_error": classify_provider_error_json(None, &err_msg, Some("stream_disconnected")),
                        "cancelled": false,
                    }));
                    return;
                }

                // Clean EOF from server.
                let _ = tx.send(json!({
                    "kind": "completed",
                    "last_event_id": last_event_id,
                    "cancelled": false,
                }));
                return;
            }
            Err(err) => {
                let msg = err.to_string();
                if auto_reconnect && attempt < max_reconnects && !cancel.load(Ordering::Acquire) {
                    attempt += 1;
                    let delay_ms = (500u64 << attempt.min(5)).min(15_000);
                    let _ = tx.send(json!({
                        "kind": "reconnecting",
                        "attempt": attempt,
                        "delay_ms": delay_ms,
                        "reason": msg,
                        "last_event_id": last_event_id,
                    }));
                    sleep_cancellable(delay_ms, &cancel);
                    continue;
                }
                let _ = tx.send(json!({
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
    let timeout_ms = req
        .get("timeout_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(800)
        .clamp(50, 5_000);
    let hosts = if let Some(target_str) = req
        .get("target_addr")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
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

/// Core-owned Automation recurrence & due-occurrence planner backed by
/// `nola_modules::scheduler` so iOS `BGTaskScheduler`, Android `WorkManager`,
/// and macOS `NSBackgroundActivityScheduler` share identical cron semantics.
///
/// Supports either:
/// - Single schedule: `{"schedule": "0 9 * * 1-5", "now_ms": ..., "count": 5, "timezone_offset_secs": 28800}`
///   (or `{"frequency": "weekdays", "time": "09:00", "weekday": 1}`)
/// - Batch evaluation: `{"automations": [...], "now_ms": ..., "timezone_offset_secs": ...}`
pub fn automation_plan_json(req: &Value) -> Value {
    let now_ms = req
        .get("now_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(nola_types::now_ms);
    let tz_offset = req
        .get("timezone_offset_secs")
        .and_then(|v| v.as_i64())
        .and_then(|s| i32::try_from(s).ok())
        .and_then(FixedOffset::east_opt);
    let count = req
        .get("count")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .clamp(1, 20) as usize;

    if let Some(arr) = req.get("automations").and_then(|v| v.as_array()) {
        let mut items = Vec::with_capacity(arr.len());
        let mut due_ids = Vec::new();
        let mut earliest_next_ms: Option<i64> = None;

        for raw in arr {
            let Some(rec) = nola_modules::scheduler::parse_automation_value(raw, Path::new("."))
            else {
                continue;
            };
            let upcoming = compute_upcoming_runs(&rec.schedule, now_ms, tz_offset, count);
            let next_ms = upcoming.first().copied();
            let is_due = if rec.enabled {
                is_automation_due(&rec.schedule, rec.last_run_ms, now_ms, tz_offset)
            } else {
                false
            };
            if is_due {
                due_ids.push(rec.id.clone());
            }
            if rec.enabled {
                if let Some(n) = next_ms {
                    earliest_next_ms = Some(match earliest_next_ms {
                        Some(cur) => cur.min(n),
                        None => n,
                    });
                }
            }
            items.push(json!({
                "id": rec.id,
                "name": rec.name,
                "enabled": rec.enabled,
                "schedule": rec.schedule,
                "valid": next_ms.is_some(),
                "is_due": is_due,
                "next_run_ms": next_ms,
                "upcoming_runs_ms": upcoming,
            }));
        }

        return json!({
            "ok": true,
            "now_ms": now_ms,
            "due_ids": due_ids,
            "earliest_next_run_ms": earliest_next_ms,
            "items": items,
        });
    }

    let cron = if let Some(explicit) = req
        .get("schedule")
        .or_else(|| req.get("cron"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        explicit.to_string()
    } else {
        let freq = req
            .get("frequency")
            .and_then(|v| v.as_str())
            .unwrap_or("daily");
        nola_modules::scheduler::derive_cron_from_frequency(
            freq,
            req.get("time").and_then(|v| v.as_str()),
            req.get("weekday"),
        )
    };

    let last_run_ms = req
        .get("last_run_ms")
        .or_else(|| req.get("lastRunMs"))
        .and_then(|v| v.as_i64());
    let upcoming = compute_upcoming_runs(&cron, now_ms, tz_offset, count);
    let next_ms = upcoming.first().copied();
    let is_due = is_automation_due(&cron, last_run_ms, now_ms, tz_offset);

    json!({
        "ok": next_ms.is_some(),
        "schedule": cron,
        "valid": next_ms.is_some(),
        "now_ms": now_ms,
        "is_due": is_due,
        "next_run_ms": next_ms,
        "upcoming_runs_ms": upcoming,
    })
}

fn compute_upcoming_runs(
    cron_expr: &str,
    after_ms: i64,
    tz_offset: Option<FixedOffset>,
    count: usize,
) -> Vec<i64> {
    let mut out = Vec::with_capacity(count);
    let mut cursor_ms = after_ms;
    for _ in 0..count {
        let next = next_ms_for_offset(cron_expr, cursor_ms, tz_offset);
        let Some(ts) = next else { break };
        out.push(ts);
        cursor_ms = ts;
    }
    out
}

fn next_ms_for_offset(
    cron_expr: &str,
    after_ms: i64,
    tz_offset: Option<FixedOffset>,
) -> Option<i64> {
    let utc_dt = DateTime::<Utc>::from_timestamp_millis(after_ms)?;
    if let Some(offset) = tz_offset {
        let dt = offset.from_utc_datetime(&utc_dt.naive_utc());
        nola_modules::scheduler::next_scheduled_at_ms_tz(cron_expr, dt)
    } else {
        let dt = utc_dt.with_timezone(&Local);
        nola_modules::scheduler::next_scheduled_at_ms_tz(cron_expr, dt)
    }
}

fn is_automation_due(
    cron_expr: &str,
    last_run_ms: Option<i64>,
    now_ms: i64,
    tz_offset: Option<FixedOffset>,
) -> bool {
    let Some(utc_now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return false;
    };
    let matches_current_minute = if let Some(offset) = tz_offset {
        let dt = offset.from_utc_datetime(&utc_now.naive_utc());
        nola_modules::scheduler::cron_matches_tz(cron_expr, dt)
    } else {
        let dt = utc_now.with_timezone(&Local);
        nola_modules::scheduler::cron_matches_tz(cron_expr, dt)
    };
    if matches_current_minute {
        let already_ran_this_minute = last_run_ms.is_some_and(|last| last / 60_000 >= now_ms / 60_000);
        if !already_ran_this_minute {
            return true;
        }
    }
    if let Some(last) = last_run_ms {
        if last < now_ms {
            if let Some(missed_next) = next_ms_for_offset(cron_expr, last, tz_offset) {
                return missed_next <= now_ms;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn remote_host_request_json_attaches_bearer_and_parses_json() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let handle = std::thread::spawn(move || {
            let req = server.recv().unwrap();
            assert_eq!(req.url(), "/api/health?verbose=true");
            let auth = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str().to_string());
            assert_eq!(auth.as_deref(), Some("Bearer secret-pair-token"));
            let resp = tiny_http::Response::from_string(r#"{"status":"healthy","version":"2.0"}"#)
                .with_header(
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                );
            let _ = req.respond(resp);
        });

        let out = remote_host_request_json(&json!({
            "base_url": format!("http://{addr}"),
            "path": "/api/health",
            "query": {"verbose": true},
            "access_token": "secret-pair-token"
        }));
        handle.join().unwrap();
        assert_eq!(out["ok"], true);
        assert_eq!(out["status"], 200);
        assert_eq!(out["body"]["status"], "healthy");
    }

    #[test]
    fn remote_host_sse_stream_parses_multiline_events_and_tracks_last_id() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let handle = std::thread::spawn(move || {
            let req = server.recv().unwrap();
            let sse_body = concat!(
                ": heartbeat\n\n",
                "id: 101\n",
                "event: text_delta\n",
                "data: {\"delta\":\"hello \"}\n\n",
                "id: 102\n",
                "event: text_delta\n",
                "data: {\"delta\":\"world\"}\n\n"
            );
            let resp = tiny_http::Response::from_string(sse_body).with_header(
                tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
            );
            let _ = req.respond(resp);
        });

        let stream = CoreRemoteHostStream::start(&json!({
            "base_url": format!("http://{addr}"),
            "path": "/api/events",
            "access_token": "tok-1"
        }))
        .unwrap();

        let mut deltas = String::new();
        let mut last_id = None;
        for _ in 0..30 {
            let ev = stream.poll(500);
            match ev["kind"].as_str().unwrap_or("") {
                "sse_event" => {
                    assert_eq!(ev["event"], "text_delta");
                    deltas.push_str(ev["data"]["delta"].as_str().unwrap_or(""));
                }
                "completed" => {
                    last_id = ev["last_event_id"].as_str().map(ToString::to_string);
                    break;
                }
                "error" => panic!("unexpected SSE error: {ev}"),
                "eof" => break,
                _ => {}
            }
        }
        handle.join().unwrap();
        assert_eq!(deltas, "hello world");
        assert_eq!(last_id.as_deref(), Some("102"));
    }

    #[test]
    fn lan_discover_json_finds_loopback_udp_responder() {
        let ann = lan_discovery::LanHostAnnouncement {
            host_id: "host-test-lan-1".into(),
            name: "Office Mac".into(),
            ip: Ipv4Addr::new(192, 168, 1, 55),
            port: 5001,
            version: "2.0.0".into(),
            tailcat: false,
        };
        let adv = lan_discovery::start_udp_responder_on_port(0, ann).unwrap();
        let addr = adv.udp_local_addr().unwrap();
        let out = lan_discover_json(&json!({
            "target_addr": format!("127.0.0.1:{}", addr.port()),
            "timeout_ms": 200
        }));
        assert_eq!(out["ok"], true);
        assert_eq!(out["count"], 1);
        assert_eq!(out["hosts"][0]["host_id"], "host-test-lan-1");
        assert_eq!(out["hosts"][0]["name"], "Office Mac");
    }

    #[test]
    fn automation_plan_json_evaluates_cron_and_batch_due_items() {
        // 2026-01-05 09:00:00 UTC (Monday) = 1767603600000 ms
        let mon_9am_utc_ms: i64 = 1_767_603_600_000;
        let single = automation_plan_json(&json!({
            "frequency": "weekdays",
            "time": "09:00",
            "now_ms": mon_9am_utc_ms,
            "timezone_offset_secs": 0,
            "count": 3
        }));
        assert_eq!(single["ok"], true);
        assert_eq!(single["schedule"], "0 9 * * 1-5");
        assert_eq!(single["is_due"], true);
        assert_eq!(single["upcoming_runs_ms"].as_array().unwrap().len(), 3);

        let batch = automation_plan_json(&json!({
            "now_ms": mon_9am_utc_ms,
            "timezone_offset_secs": 0,
            "automations": [
                {
                    "id": "auto-due",
                    "name": "Morning Digest",
                    "schedule": "0 9 * * 1-5",
                    "prompt": "Summarize inbox",
                    "enabled": true,
                    "last_run_ms": mon_9am_utc_ms - 86_400_000
                },
                {
                    "id": "auto-disabled",
                    "name": "Paused Job",
                    "schedule": "0 9 * * 1-5",
                    "prompt": "Skip me",
                    "enabled": false
                }
            ]
        }));
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["due_ids"], json!(["auto-due"]));
        assert!(batch["earliest_next_run_ms"].as_i64().is_some());
    }
}
