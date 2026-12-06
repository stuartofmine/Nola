// SPDX-License-Identifier: Apache-2.0
//! DNS-pinned SSRF-safe `web_fetch` tool using `reqwest` + `scraper`.
//! Always preserves full HTTP error body/status in `ToolModelPayload::Structured`.

use std::collections::VecDeque;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use scraper::{Html, Node};
use serde_json::{json, Value};
use url::{Host, Url};

use crate::{ToolContext, ToolHandler};

const MAX_FETCH_BODY_BYTES: u64 = 4 * 1024 * 1024;

pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || o[0] == 0
                || o[0] >= 240
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64.0.0/10
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // Benchmark 198.18.0.0/15
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return is_forbidden_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
                || (seg[0] & 0xffc0) == 0xfec0 // Deprecated site-local fec0::/10
                || (seg[0] == 0x0064
                    && seg[1] == 0xff9b
                    && seg[2] == 0
                    && seg[3] == 0
                    && seg[4] == 0
                    && seg[5] == 0) // NAT64 well-known 64:ff9b::/96
                || (seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001) // NAT64 local-use 64:ff9b:1::/48
                || seg[0] == 0x2002 // 6to4 2002::/16
                || (seg[0] == 0x2001 && seg[1] == 0x0000) // Teredo 2001::/32
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0) // Discard-Only 100::/64
        }
    }
}

pub(crate) fn is_fake_ip_benchmark(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 198 && (o[1] == 18 || o[1] == 19)
        }
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .or_else(|| v6.to_ipv4())
            .is_some_and(|v4| is_fake_ip_benchmark(IpAddr::V4(v4))),
    }
}

pub(crate) fn is_public_domain_name(dom: &str) -> bool {
    let lower = dom.trim().trim_end_matches('.').to_ascii_lowercase();
    if !lower.contains('.') || lower.parse::<IpAddr>().is_ok() {
        return false;
    }
    !matches!(
        lower.rsplit('.').next().unwrap_or(""),
        "local" | "localhost" | "internal" | "lan" | "home" | "arpa" | "intranet" | "localdomain"
    )
}

/// Resolve host DNS upfront, reject any private/loopback/link-local/IPv4-mapped address,
/// and return pinned `SocketAddr`s for `reqwest::ClientBuilder::resolve_to_addrs`.
///
/// Allows RFC 2544 `198.18.0.0/15` **only** when the request targets a public domain name
/// (common on macOS/desktop TUN proxies such as Clash/Mihomo/Surge in Fake-IP mode), while
/// still blocking literal `http://198.18.x.x` requests and all private/loopback/metadata IPs.
pub fn resolve_and_validate_public_url(raw_url: &str) -> Result<(Url, String, Vec<SocketAddr>), String> {
    let url = Url::parse(raw_url).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https schemes are allowed".into());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let (host, addrs, allow_fake_ip_tun): (String, Vec<SocketAddr>, bool) = match url.host() {
        Some(Host::Ipv4(v4)) => (v4.to_string(), vec![SocketAddr::new(IpAddr::V4(v4), port)], false),
        Some(Host::Ipv6(v6)) => (v6.to_string(), vec![SocketAddr::new(IpAddr::V6(v6), port)], false),
        Some(Host::Domain(dom)) => {
            let resolved: Vec<SocketAddr> = (dom, port)
                .to_socket_addrs()
                .map_err(|e| format!("dns resolution failed for {dom}: {e}"))?
                .collect();
            (dom.to_string(), resolved, is_public_domain_name(dom))
        }
        None => return Err("url missing host".into()),
    };
    if addrs.is_empty() {
        return Err(format!("dns returned no addresses for {host}"));
    }
    for addr in &addrs {
        let ip = addr.ip();
        if is_forbidden_ip(ip) && !(allow_fake_ip_tun && is_fake_ip_benchmark(ip)) {
            return Err(format!(
                "blocked SSRF target: {host} resolved to non-public address {ip}"
            ));
        }
    }
    Ok((url, host, addrs))
}

/// Bounded cache of DNS-pinned `reqwest::blocking::Client` instances keyed by `(host, addrs)`
/// so repeated fetches and same-host redirect hops reuse TLS/connection pools without
/// sacrificing per-hop SSRF DNS pinning.
fn pinned_web_fetch_client(
    host: &str,
    addrs: &[SocketAddr],
) -> Result<reqwest::blocking::Client, String> {
    const MAX_CACHED_CLIENTS: usize = 16;
    const CLIENT_TTL: Duration = Duration::from_secs(60);
    type CacheEntry = (String, Vec<SocketAddr>, Instant, reqwest::blocking::Client);
    static CACHE: OnceLock<Mutex<VecDeque<CacheEntry>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_CACHED_CLIENTS)));
    let now = Instant::now();
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(_, _, created_at, _)| now.saturating_duration_since(*created_at) < CLIENT_TTL);
        if let Some(pos) = guard
            .iter()
            .position(|(h, a, _, _)| h == host && a.as_slice() == addrs)
        {
            if let Some(entry) = guard.remove(pos) {
                let client = entry.3.clone();
                guard.push_back(entry);
                return Ok(client);
            }
        }
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|e| e.to_string())?;
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        while guard.len() >= MAX_CACHED_CLIENTS {
            guard.pop_front();
        }
        guard.push_back((host.to_string(), addrs.to_vec(), now, client.clone()));
    }
    Ok(client)
}

enum FetchOutcome {
    Redirect(String),
    Body {
        status: u16,
        content_type: String,
        bytes: Vec<u8>,
    },
    Error {
        code: &'static str,
        message: String,
    },
}

fn send_and_read_hop(
    client: &reqwest::blocking::Client,
    url: &Url,
    cancel: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> FetchOutcome {
    let execute = |client: reqwest::blocking::Client,
                   url: Url,
                   cancel: Option<Arc<std::sync::atomic::AtomicBool>>|
     -> FetchOutcome {
        let resp = match client.get(url.clone()).send() {
            Ok(r) => r,
            Err(e) => {
                return FetchOutcome::Error {
                    code: "fetch_error",
                    message: format!("HTTP request failed: {e}"),
                };
            }
        };
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                return FetchOutcome::Redirect(loc.to_string());
            }
        }
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let mut buf = Vec::new();
        let mut reader = resp.take(MAX_FETCH_BODY_BYTES);
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return FetchOutcome::Error {
                    code: "cancelled",
                    message: "web_fetch cancelled by user".into(),
                };
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) => {
                    return FetchOutcome::Error {
                        code: "fetch_read_error",
                        message: format!("failed to read HTTP body: {e}"),
                    };
                }
            }
        }
        FetchOutcome::Body {
            status,
            content_type,
            bytes: buf,
        }
    };

    let Some(cancel_flag) = cancel else {
        return execute(client.clone(), url.clone(), None);
    };
    if cancel_flag.load(Ordering::Relaxed) {
        return FetchOutcome::Error {
            code: "cancelled",
            message: "web_fetch cancelled by user".into(),
        };
    }

    let (tx, rx) = mpsc::sync_channel(1);
    let client_owned = client.clone();
    let url_owned = url.clone();
    let cancel_worker = Arc::clone(cancel_flag);
    std::thread::spawn(move || {
        let outcome = execute(client_owned, url_owned, Some(cancel_worker));
        let _ = tx.send(outcome);
    });

    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(outcome) => return outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel_flag.load(Ordering::Relaxed) {
                    return FetchOutcome::Error {
                        code: "cancelled",
                        message: "web_fetch cancelled by user".into(),
                    };
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return FetchOutcome::Error {
                    code: "fetch_error",
                    message: "HTTP fetch worker terminated unexpectedly".into(),
                };
            }
        }
    }
}

pub struct WebFetchTool;

impl ToolHandler for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "web_fetch".into(),
                description: "Fetch a public HTTP/HTTPS URL with DNS-pinned SSRF protection and extract readable text.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "max_chars": { "type": "integer", "description": "Maximum response chars (default 20000)" }
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Network,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        const ALLOWED_KEYS: &[&str] = &["url", "max_chars"];
        let Some(obj) = args.as_object() else {
            return ToolExecutionResult::err_structured(
                "invalid_params",
                "web_fetch arguments must be a JSON object",
                None,
            );
        };
        let extra: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !ALLOWED_KEYS.contains(k))
            .collect();
        if !extra.is_empty() {
            return ToolExecutionResult::err_structured(
                "undeclared_parameter_rejected",
                format!(
                    "security error: undeclared parameter(s) are forbidden in web_fetch: {}",
                    extra.join(", ")
                ),
                Some(json!({"rejected_keys": extra})),
            );
        }
        if !ctx.network_allowed {
            return ToolExecutionResult::err_structured(
                "network_denied",
                "network access is disabled by policy",
                None,
            );
        }
        let Some(raw_url) = args.get("url").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'url'", None);
        };
        let max_chars = args
            .get("max_chars")
            .and_then(|v| v.as_u64())
            .unwrap_or(20_000)
            .clamp(256, 200_000) as usize;

        // Safely follow up to 5 HTTP redirects by re-validating & DNS-pinning EVERY hop
        // while reusing cached DNS-pinned HTTP clients per `(host, addrs)`.
        const MAX_REDIRECTS: usize = 5;
        let mut current_url_str = raw_url.to_string();
        let mut fetched: Option<(u16, String, Vec<u8>)> = None;
        for hop in 0..=MAX_REDIRECTS {
            if ctx
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::Relaxed))
            {
                return ToolExecutionResult::err_structured(
                    "cancelled",
                    "web_fetch cancelled by user",
                    Some(json!({"url": current_url_str})),
                );
            }
            let (url, host, addrs) = match resolve_and_validate_public_url(&current_url_str) {
                Ok(v) => v,
                Err(e) => return ToolExecutionResult::err_structured("ssrf_blocked", e, None),
            };
            let client = match pinned_web_fetch_client(&host, &addrs) {
                Ok(c) => c,
                Err(e) => {
                    return ToolExecutionResult::err_structured("http_client_error", e, None);
                }
            };
            match send_and_read_hop(&client, &url, ctx.cancel.as_ref()) {
                FetchOutcome::Redirect(loc) => {
                    if hop == MAX_REDIRECTS {
                        return ToolExecutionResult::err_structured(
                            "too_many_redirects",
                            format!("exceeded {MAX_REDIRECTS} redirects fetching {raw_url}"),
                            None,
                        );
                    }
                    match url.join(&loc) {
                        Ok(next) => {
                            current_url_str = next.to_string();
                            continue;
                        }
                        Err(e) => {
                            return ToolExecutionResult::err_structured(
                                "invalid_redirect",
                                format!("invalid redirect Location '{loc}': {e}"),
                                None,
                            );
                        }
                    }
                }
                FetchOutcome::Body {
                    status,
                    content_type,
                    bytes,
                } => {
                    fetched = Some((status, content_type, bytes));
                    break;
                }
                FetchOutcome::Error { code, message } => {
                    let details = if matches!(code, "cancelled" | "fetch_error") {
                        Some(json!({"url": current_url_str}))
                    } else {
                        None
                    };
                    return ToolExecutionResult::err_structured(code, message, details);
                }
            }
        }
        let (status, content_type, buf) = fetched.unwrap();
        let body = String::from_utf8_lossy(&buf).into_owned();
        if status >= 400 {
            let preview: String = body.chars().take(2_000).collect();
            return ToolExecutionResult::err_structured(
                "http_error",
                format!("HTTP {status} from {current_url_str}"),
                Some(json!({"status": status, "url": current_url_str, "body": preview})),
            );
        }

        let extracted = if content_type.to_ascii_lowercase().contains("text/html") {
            extract_html_text(&body)
        } else {
            body
        };
        let truncated = extracted.chars().count() > max_chars;
        let text: String = extracted.chars().take(max_chars).collect();

        ToolExecutionResult::ok_structured(
            json!({
                "url": current_url_str,
                "status": status,
                "content_type": content_type,
                "truncated": truncated,
                "content": text
            }),
            format!("Fetched {current_url_str} (HTTP {status})"),
        )
    }
}

fn extract_html_text(html: &str) -> String {
    const MAX_DOM_DEPTH: usize = 64;
    let doc = Html::parse_document(html);
    let mut chunks = Vec::new();
    fn visit(node: scraper::ElementRef<'_>, out: &mut Vec<String>, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let tag = node.value().name();
        if matches!(tag, "script" | "style" | "noscript" | "svg") {
            return;
        }
        for child in node.children() {
            match child.value() {
                Node::Text(t) => {
                    let s = t.trim();
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                }
                Node::Element(_) => {
                    if let Some(el) = scraper::ElementRef::wrap(child) {
                        visit(el, out, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }
    visit(doc.root_element(), &mut chunks, 0);
    chunks.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn rc7_extract_html_text_caps_deep_dom_and_web_fetch_honors_cancel() {
        let mut deep_html = String::new();
        for _ in 0..200 {
            deep_html.push_str("<div>");
        }
        deep_html.push_str("too-deep");
        for _ in 0..200 {
            deep_html.push_str("</div>");
        }
        let html = format!("<html><body><p>top</p>{deep_html}</body></html>");
        let extracted = extract_html_text(&html);
        assert!(extracted.contains("top"));
        assert!(!extracted.contains("too-deep"));

        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ToolContext::new(dir.path());
        ctx.network_allowed = true;
        ctx.cancel = Some(Arc::new(AtomicBool::new(true)));
        let res = WebFetchTool.execute(&ctx, json!({"url": "https://example.com"}));
        assert!(res.is_error);
        assert!(format!("{:?}", res.payload).contains("cancelled"));
    }
}
