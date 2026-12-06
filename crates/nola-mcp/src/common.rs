// SPDX-License-Identifier: Apache-2.0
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

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use nola_types::{McpServerConfig, McpTransport};
    use serde_json::json;
    use std::net::TcpListener;
    use std::thread;

    pub(crate) struct RawHttpRequest {
        pub method: String,
        pub path: String,
        pub body: String,
    }

    impl RawHttpRequest {
        pub(crate) fn json_body(&self) -> Value {
            if self.body.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&self.body).unwrap_or(Value::Null)
            }
        }
    }

    pub(crate) fn read_http_request(stream: &mut TcpStream) -> RawHttpRequest {
        let (mut buf, header_end) = read_http_header_block(stream, 64 * 1024).unwrap();
        let header_end = if header_end == 0 { buf.len() } else { header_end };
        let header_str = String::from_utf8_lossy(&buf[..header_end]);
        let (method, path) = parse_http_request_line(&header_str);
        let method = method.to_string();
        let path = path.to_string();
        let content_len = header_str
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut tmp = [0u8; 4096];
        while buf.len() < header_end + content_len {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = if content_len > 0 {
            String::from_utf8_lossy(&buf[header_end..header_end + content_len]).into_owned()
        } else {
            String::new()
        };
        RawHttpRequest { method, path, body }
    }

    pub(crate) fn write_json_http(stream: &mut TcpStream, status: &str, body: &Value) {
        write_http_response(stream, status, "application/json", &body.to_string());
    }

    pub(crate) fn write_empty_http(stream: &mut TcpStream, status: &str) {
        let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    }

    pub(crate) fn spawn_mock_http_server<F>(
        requests: usize,
        mut handler: F,
    ) -> (String, thread::JoinHandle<()>)
    where
        F: FnMut(&mut TcpStream, RawHttpRequest, &str) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let base_srv = base.clone();
        let handle = thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let req = read_http_request(&mut stream);
                handler(&mut stream, req, &base_srv);
            }
        });
        (base, handle)
    }

    pub(crate) fn rpc_ok(id: Option<Value>, result: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }

    pub(crate) fn test_server_config(
        id: &str,
        name: &str,
        transport: McpTransport,
    ) -> McpServerConfig {
        McpServerConfig {
            id: id.into(),
            name: name.into(),
            transport,
            enabled: true,
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            oauth_client_id: None,
            oauth_scopes: vec![],
        }
    }

    pub(crate) fn test_http_config(id: &str, name: &str, url: String) -> McpServerConfig {
        let mut cfg = test_server_config(id, name, McpTransport::StreamableHttp);
        cfg.url = Some(url);
        cfg
    }

    pub(crate) fn test_stdio_config(
        id: &str,
        name: &str,
        command: &str,
        args: Vec<String>,
    ) -> McpServerConfig {
        let mut cfg = test_server_config(id, name, McpTransport::Stdio);
        cfg.command = Some(command.into());
        cfg.args = args;
        cfg
    }

    pub(crate) fn test_sh_config(id: &str, name: &str, script: impl Into<String>) -> McpServerConfig {
        test_stdio_config(id, name, "/bin/sh", vec!["-c".into(), script.into()])
    }
}
