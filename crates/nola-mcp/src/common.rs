// SPDX-License-Identifier: AGPL-3.0-only
//! Crate-internal helpers shared across `lib`, `transport`, and `oauth`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use reqwest::blocking::Response;
use serde_json::Value;

use crate::McpError;

/// Per-key lock table used to serialize per-server connection and OAuth refresh operations.
pub(crate) struct KeyedLocks(Mutex<BTreeMap<String, Arc<Mutex<()>>>>);

impl KeyedLocks {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    pub(crate) fn lock_for(&self, key: &str) -> Arc<Mutex<()>> {
        let mut locks = self.0.lock().unwrap();
        Arc::clone(
            locks
                .entry(key.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
}

pub(crate) fn trim_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn non_empty_str(val: &Value, key: &str) -> Option<String> {
    trim_non_empty(val.get(key).and_then(Value::as_str)).map(ToString::to_string)
}

pub(crate) fn is_loopback_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }
    let clean = lower.trim_start_matches('[').trim_end_matches(']');
    clean
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

pub(crate) fn read_bounded_json(
    resp: Response,
    max_bytes: u64,
    label: &str,
    make_err: impl Fn(String) -> McpError,
) -> Result<Value, McpError> {
    let mut body = Vec::new();
    resp.take(max_bytes.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|e| make_err(format!("failed reading {label} response body: {e}")))?;
    if body.len() as u64 > max_bytes {
        return Err(make_err(format!(
            "{label} response exceeded {max_bytes} byte limit"
        )));
    }
    serde_json::from_slice(&body)
        .map_err(|e| make_err(format!("invalid {label} json response: {e}")))
}

pub(crate) fn read_error_snippet(resp: Response, max_bytes: u64, max_chars: usize) -> String {
    let mut body = Vec::new();
    let _ = resp.take(max_bytes).read_to_end(&mut body);
    String::from_utf8_lossy(&body)
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) fn read_http_header_block(
    stream: &mut TcpStream,
    max_bytes: usize,
) -> Result<(Vec<u8>, usize), ()> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok((buf, 0)),
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                let take = n.min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    return Ok((buf, pos + 4));
                }
                if n > remaining || buf.len() >= max_bytes {
                    return Err(());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok((buf, 0)),
        }
    }
}

pub(crate) fn parse_http_request_line(raw: &str) -> (&str, &str) {
    let first_line = raw.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    (parts.next().unwrap_or(""), parts.next().unwrap_or(""))
}

pub(crate) fn write_http_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}
