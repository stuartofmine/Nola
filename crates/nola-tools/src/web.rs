// SPDX-License-Identifier: AGPL-3.0-only
//! DNS-pinned SSRF-safe `web_fetch` tool using `reqwest` + `scraper`.
//! Always preserves full HTTP error body/status in `ToolModelPayload::Structured`.

use std::collections::VecDeque;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use scraper::{Html, Node};
use serde_json::{json, Value};
use url::Url;

use crate::{ToolContext, ToolHandler};

const MAX_FETCH_BODY_BYTES: u64 = 16 * 1024 * 1024;

pub use nola_types::net::is_forbidden_ip;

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
    let host = url.host_str().ok_or("url missing host")?.trim_matches(['[', ']']).to_owned();
    let addrs = nola_types::net::public_addresses(&host, url.port_or_known_default().unwrap_or(80))?;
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
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, addrs)
        // Some sites refuse requests that do not name a program.
        .user_agent("Nola/2.0")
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
    headers: &[(String, String)],
    max_bytes: u64,
    cancel: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> FetchOutcome {
    let mut request = client.get(url.clone()).timeout(Duration::from_secs(20 + max_bytes / (1024 * 1024)));
    for (name, value) in headers { request = request.header(name, value); }
    let execute = move |request: reqwest::blocking::RequestBuilder,
                   cancel: Option<Arc<std::sync::atomic::AtomicBool>>|
     -> FetchOutcome {
        let resp = match request.send() {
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
        let mut reader = resp.take(max_bytes);
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return FetchOutcome::Error {
                    code: "cancelled",
                    message: CANCELLED.into(),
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
        return execute(request, None);
    };
    if cancel_flag.load(Ordering::Relaxed) {
        return FetchOutcome::Error {
            code: "cancelled",
            message: CANCELLED.into(),
        };
    }

    let (tx, rx) = mpsc::sync_channel(1);
    let cancel_worker = Arc::clone(cancel_flag);
    std::thread::spawn(move || {
        let outcome = execute(request, Some(cancel_worker));
        let _ = tx.send(outcome);
    });

    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(outcome) => return outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel_flag.load(Ordering::Relaxed) {
                    return FetchOutcome::Error {
                        code: "cancelled",
                        message: CANCELLED.into(),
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

const CANCELLED: &str = "web_fetch cancelled by user";

pub struct FetchedPage {
    /// Where the redirects ended.
    pub url: Url,
    pub status: u16,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

pub struct FetchError { pub code: &'static str, pub message: String, pub url: String }

/// Resolve a host off this thread, so that a stop or a slow name server never holds it.
fn resolve_with_deadline(url: &str, cancel: Option<&Arc<std::sync::atomic::AtomicBool>>) -> Result<(Url, String, Vec<SocketAddr>), (&'static str, String)> {
    use std::sync::atomic::AtomicUsize;
    const MAX_INFLIGHT_DNS_LOOKUPS: usize = 16;
    static INFLIGHT_DNS: AtomicUsize = AtomicUsize::new(0);
    struct Slot;
    impl Drop for Slot { fn drop(&mut self) { INFLIGHT_DNS.fetch_sub(1, Ordering::AcqRel); } }
    let (taken, slot) = (INFLIGHT_DNS.fetch_add(1, Ordering::AcqRel), Slot);
    if taken >= MAX_INFLIGHT_DNS_LOOKUPS { return Err(("fetch_error", format!("too many concurrent DNS lookups in flight for {url}"))); }
    let (tx, rx) = mpsc::sync_channel(1);
    let target = url.to_owned();
    std::thread::spawn(move || {
        let _slot = slot;
        let _ = tx.send(resolve_and_validate_public_url(&target));
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err(("cancelled", CANCELLED.into())); }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(found) => return found.map_err(|e| ("ssrf_blocked", e)),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(("fetch_error", format!("DNS resolution timed out for {url}"))),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(("fetch_error", format!("DNS worker exited unexpectedly for {url}"))),
        }
    }
}

/// Read a public address and follow up to five redirects. Every hop is checked and then
/// pinned to the addresses that were checked. `headers` can hold a credential, so they
/// stay with the origin that they were given for.
pub fn fetch_public(
    raw_url: &str, headers: &[(String, String)], max_bytes: u64, cancel: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> Result<FetchedPage, FetchError> {
    const MAX_REDIRECTS: usize = 5;
    let mut at = raw_url.to_owned();
    let mut asked_origin = None;
    for _ in 0..=MAX_REDIRECTS {
        let fail = |code, message| FetchError { code, message, url: at.clone() };
        let (url, host, addrs) = resolve_with_deadline(&at, cancel).map_err(|(code, message)| fail(code, message))?;
        let client = pinned_web_fetch_client(&host, &addrs).map_err(|e| fail("http_client_error", e))?;
        let own = *asked_origin.get_or_insert_with(|| url.origin()) == url.origin();
        match send_and_read_hop(&client, &url, if own { headers } else { &[] }, max_bytes, cancel) {
            FetchOutcome::Redirect(location) => {
                let next = url.join(&location).map_err(|e| fail("invalid_redirect", format!("invalid redirect Location '{location}': {e}")))?;
                at = next.to_string();
            }
            FetchOutcome::Body { status, content_type, bytes } => return Ok(FetchedPage { url, status, content_type, bytes }),
            FetchOutcome::Error { code, message } => return Err(fail(code, message)),
        }
    }
    Err(FetchError { code: "too_many_redirects", message: format!("exceeded {MAX_REDIRECTS} redirects fetching {raw_url}"), url: at })
}

/// Text of a page or feed in the encoding that it names, as browsers read it.
pub fn decode_web_text<'a>(bytes: &'a [u8], content_type: &str) -> std::borrow::Cow<'a, str> {
    if let Some(text) = crate::binary_docs::decode_document_text(bytes) { return text; }
    fn label(text: &str) -> Option<&'static encoding_rs::Encoding> {
        static NAMED: OnceLock<regex::Regex> = OnceLock::new();
        let named = NAMED.get_or_init(|| regex::Regex::new(r#"(?i)(?:charset|encoding)\s*=\s*["']?([\w.:-]+)"#).expect("static pattern"));
        encoding_rs::Encoding::for_label(named.captures(text)?.get(1)?.as_str().as_bytes())
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]);
    match label(content_type).or_else(|| label(&head)) {
        Some(encoding) => encoding.decode(bytes).0,
        None => String::from_utf8_lossy(bytes),
    }
}

pub struct WebFetchTool;

impl ToolHandler for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "web_fetch".into(),
                description: "Fetch public HTTP/HTTPS pages or APIs without launching a browser, preserving Markdown links `[text](url)` from HTML. Always prefer web_fetch/web_search for public articles, paper lists, docs, and link extraction; only use browser when JavaScript rendering, interactive UI actions, or signed-in pages are required.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "max_chars": { "type": "integer", "description": "Maximum response chars (default 20000)" },
                        "description": { "type": "string", "description": "Short natural-language summary of why you are fetching this page (shown to the user)" }
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Network,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        const ALLOWED_KEYS: &[&str] = &["url", "max_chars", "description"];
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

        let page = match fetch_public(raw_url, &[], MAX_FETCH_BODY_BYTES, ctx.cancel.as_ref()) {
            Ok(page) => page,
            Err(e) => return ToolExecutionResult::err_structured(e.code, e.message, Some(json!({"url": e.url}))),
        };
        let (status, content_type, current_url_str) = (page.status, page.content_type, page.url.to_string());
        if status >= 400 {
            let body = decode_web_text(&page.bytes, &content_type);
            let preview: String = body.chars().take(2_000).collect();
            return ToolExecutionResult::err_structured(
                "http_error",
                format!("HTTP {status} from {current_url_str}"),
                Some(json!({"status": status, "url": current_url_str, "body": preview})),
            );
        }

        let ct_lower = content_type.to_ascii_lowercase();
        let is_explicit_html = ct_lower.contains("text/html") || ct_lower.contains("application/xhtml+xml");
        // PDF and Office files are read directly from raw bytes before UTF-8 decoding (avoids ~32 MiB lossy expansion).
        let document = (!is_explicit_html)
            .then(|| crate::binary_docs::parse_document(page.url.path(), &content_type, &page.bytes))
            .filter(|read| read.format != "text");
        if let Some(read) = document.as_ref().filter(|read| read.status != "ok" && read.status != "empty" && crate::file_pipeline::looks_binary(&page.bytes)) {
            return ToolExecutionResult::err_structured(
                "unreadable_content", format!("{current_url_str} holds a file without text that can be read ({}, {} bytes)", read.status, page.bytes.len()),
                Some(json!({"url": current_url_str, "content_type": content_type})),
            );
        }
        let (extracted, is_html) = if let Some(read) = document.filter(|read| read.status == "ok") {
            (read.text, false)
        } else {
            let body = decode_web_text(&page.bytes, &content_type).into_owned();
            let is_html = is_explicit_html || (ct_lower.is_empty() && body.trim_start().starts_with('<'));
            if is_html {
                (extract_html_text_with_base(&body, Some(&page.url)), true)
            } else {
                (body, false)
            }
        };
        // Bound UTF-8 byte length so CJK pages stay comfortably below the 24 KiB spill budget.
        let max_utf8_bytes = if args.get("max_chars").is_some() {
            max_chars.saturating_mul(4).min(64 * 1024)
        } else {
            18 * 1024
        };
        let mut text = String::new();
        let mut char_count = 0usize;
        let mut truncated = false;
        for ch in extracted.chars() {
            if char_count >= max_chars || text.len() + ch.len_utf8() > max_utf8_bytes {
                truncated = true;
                break;
            }
            text.push(ch);
            char_count += 1;
        }
        if truncated && is_html {
            if let Some(pos) = text.rfind('\n') {
                if pos >= text.len() / 2 {
                    text.truncate(pos);
                }
            }
        }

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

pub fn extract_html_text(html: &str) -> String {
    extract_html_text_with_base(html, None)
}

pub(crate) fn extract_html_text_with_base(html: &str, base_url: Option<&Url>) -> String {
    const MAX_DOM_DEPTH: usize = 64;
    const MAX_LINK_URL_CHARS: usize = 240;
    let doc = Html::parse_document(html);
    let mut text = String::new();
    fn resolve_href(raw: &str, base_url: Option<&Url>) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let resolved = if let Some(base) = base_url {
            let u = base.join(trimmed).ok()?;
            if !matches!(u.scheme(), "http" | "https") {
                return None;
            }
            u.to_string()
        } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            return None;
        };
        if resolved.chars().count() > MAX_LINK_URL_CHARS {
            return None;
        }
        Some(resolved)
    }
    fn collect_inline_text(node: scraper::ElementRef<'_>, out: &mut Vec<String>, depth: usize) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        if matches!(node.value().name(), "script" | "style" | "noscript" | "svg") {
            return;
        }
        for child in node.children() {
            match child.value() {
                Node::Text(t) => {
                    let s = t.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !s.is_empty() {
                        out.push(s);
                    }
                }
                Node::Element(_) => {
                    if let Some(el) = scraper::ElementRef::wrap(child) {
                        collect_inline_text(el, out, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }
    fn visit(node: scraper::ElementRef<'_>, base_url: Option<&Url>, out: &mut String, depth: usize, verbatim: bool) {
        if depth >= MAX_DOM_DEPTH {
            return;
        }
        let tag = node.value().name();
        if matches!(tag, "script" | "style" | "noscript" | "svg") {
            return;
        }
        // Words marked up inside a sentence stay in it. Everything else begins a line.
        let inline = matches!(
            tag,
            "a" | "abbr" | "b" | "bdi" | "bdo" | "big" | "cite" | "code" | "data" | "del" | "dfn" | "em" | "font" | "i" | "ins" | "kbd" | "label" | "mark"
                | "q" | "rb" | "rp" | "rt" | "ruby" | "s" | "samp" | "small" | "span" | "strike" | "strong" | "sub" | "sup" | "time" | "tt" | "u" | "var" | "wbr"
        );
        if !inline { out.push('\n'); }
        let verbatim = verbatim || tag == "pre";
        if tag == "a" {
            if let Some(href) = node.value().attr("href").and_then(|h| resolve_href(h, base_url)) {
                let mut label_parts = Vec::new();
                collect_inline_text(node, &mut label_parts, depth + 1);
                let mut label = label_parts.join(" ");
                if label.trim().is_empty() {
                    if let Some(aria) = node.value().attr("aria-label").map(str::trim).filter(|s| !s.is_empty()) {
                        label = aria.to_string();
                    }
                }
                let label = label.trim();
                if !label.is_empty() {
                    if label == href {
                        out.push_str(&href);
                    } else {
                        let safe_label = label.replace('[', "\\[").replace(']', "\\]");
                        let safe_href = href.replace('(', "%28").replace(')', "%29");
                        out.push_str(&format!("[{safe_label}]({safe_href})"));
                    }
                    return;
                }
            }
        }
        for child in node.children() {
            match child.value() {
                Node::Text(t) if verbatim => out.push_str(t),
                Node::Text(t) => {
                    // One space at most, and none at the start of a line.
                    for (index, word) in t.split_whitespace().enumerate() {
                        if (index > 0 || t.starts_with(char::is_whitespace)) && !out.ends_with(char::is_whitespace) { out.push(' '); }
                        out.push_str(word);
                    }
                    if t.ends_with(char::is_whitespace) && !out.ends_with(char::is_whitespace) { out.push(' '); }
                }
                Node::Element(_) => {
                    if let Some(el) = scraper::ElementRef::wrap(child) {
                        visit(el, base_url, out, depth + 1, verbatim);
                    }
                }
                _ => {}
            }
        }
        if !inline { out.push('\n'); }
    }
    visit(doc.root_element(), base_url, &mut text, 0, false);
    text.lines().map(str::trim_end).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}
