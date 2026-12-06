// SPDX-License-Identifier: Apache-2.0
//! Authentication, CSRF same-origin enforcement, mobile HMAC & AES-256-GCM crypto, handoffs, and OAuth PKCE.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce, Tag};
use chrono::Utc;
use nola_types::{new_id, now_ms, sha256_hex, CanonicalError, ErrorCategory, RecoveryAction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Method, Request, Response, StatusCode};
use url::Url;

use crate::config::default_home_dir;

use super::static_assets::respond_json;

pub(super) const MAX_TRACKED_NONCES: usize = 4_096;
pub(super) const MAX_HTTP_BODY_BYTES: u64 = 32 * 1024 * 1024; // Allow image & PDF attachments up to 20 MiB raw (~27 MiB base64)
pub(super) const SESSION_TTL_MS: i64 = 7 * 24 * 3600 * 1000;
pub(super) const MAX_SESSIONS: usize = 256;
pub(super) const MOBILE_CRYPTO_AAD: &[u8] = b"nola-mobile-bridge-v1";

/// O(1) bounded replay-nonce cache with separate buckets for mobile HMAC nonces
/// and `X-Nola-Nonce` header nonces so header traffic cannot evict mobile nonces.
#[derive(Default)]
pub struct BoundedNonceCache {
    order: VecDeque<String>,
    set: HashSet<String>,
    header_order: VecDeque<String>,
    header_set: HashSet<String>,
}

impl BoundedNonceCache {
    pub fn record_if_fresh(&mut self, nonce: String) -> bool {
        Self::record_in_bucket(&mut self.order, &mut self.set, nonce)
    }

    pub fn record_header_if_fresh(&mut self, nonce: String) -> bool {
        Self::record_in_bucket(&mut self.header_order, &mut self.header_set, nonce)
    }

    fn record_in_bucket(
        order: &mut VecDeque<String>,
        set: &mut HashSet<String>,
        nonce: String,
    ) -> bool {
        if set.contains(&nonce) {
            return false;
        }
        if order.len() >= MAX_TRACKED_NONCES {
            if let Some(oldest) = order.pop_front() {
                set.remove(&oldest);
            }
        }
        set.insert(nonce.clone());
        order.push_back(nonce);
        true
    }
}

/// Constant-time byte comparison to prevent timing leaks on secret tokens and HMACs.
pub(super) fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff: u8 = if ab.len() == bb.len() { 0 } else { 1 };
    for i in 0..max_len {
        let x = ab.get(i).copied().unwrap_or(0);
        let y = bb.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

/// Generate 32 cryptographically random bytes via the OS CSPRNG (`getrandom`).
pub(super) fn random_bytes_32() -> [u8; 32] {
    let mut buf = [0u8; 32];
    if getrandom::getrandom(&mut buf).is_ok() {
        return buf;
    }
    let seed = format!("{}:{}:{}:{}", new_id(), new_id(), new_id(), now_ms());
    let digest = Sha256::digest(seed.as_bytes());
    buf.copy_from_slice(&digest);
    buf
}

/// Generate a 12-byte AES-GCM nonce directly from the OS CSPRNG (fails closed on RNG failure).
fn random_nonce_12() -> Result<[u8; 12], String> {
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).map_err(|e| format!("csprng nonce failure: {e}"))?;
    Ok(nonce)
}

pub(super) fn generate_hex_token_32() -> String {
    hex::encode(random_bytes_32())
}

pub(super) fn mobile_access_token_path() -> PathBuf {
    if let Ok(nola_home) = std::env::var("NOLA_HOME") {
        let trimmed = nola_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("web/mobile-access-token");
        }
    }
    default_home_dir().join(".nola/web/mobile-access-token")
}

/// Load or initialize the 32-byte hex access token (`NOLA_WEB_ACCESS_TOKEN` or `~/.nola/web/mobile-access-token` with mode 0600).
/// Returns `(token, is_env_override)`.
pub(super) fn load_or_create_web_access_token() -> (String, bool) {
    if let Ok(env_tok) = std::env::var("NOLA_WEB_ACCESS_TOKEN") {
        let trimmed = env_tok.trim();
        if !trimmed.is_empty() {
            return (trimmed.to_string(), true);
        }
    }
    let path = mobile_access_token_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return (trimmed.to_string(), false);
        }
    }
    let token = generate_hex_token_32();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = nola_store::vault::atomic_write_restricted(&path, format!("{token}\n").as_bytes());
    (token, false)
}

/// Fail-closed same-origin CSRF check for all mutating HTTP requests.
pub fn validate_same_origin(request: &Request) -> Result<(), &'static str> {
    if matches!(
        request.method(),
        Method::Get | Method::Head | Method::Options
    ) {
        return Ok(());
    }
    let host = header_value(request, "host").map(str::trim).unwrap_or("");
    if host.is_empty() {
        return Err("missing Host header");
    }
    let sfs = header_value(request, "sec-fetch-site");
    let origin = header_value(request, "origin");

    if let Some(sfs_val) = sfs {
        let lower = sfs_val.trim().to_ascii_lowercase();
        if !matches!(lower.as_str(), "same-origin" | "none") {
            return Err("rejected cross-site request via Sec-Fetch-Site");
        }
    }
    if let Some(origin_val) = origin {
        if !url_matches_host(origin_val, host)? {
            return Err("Origin header does not match Host");
        }
        return Ok(());
    }
    if sfs.is_some() {
        return Ok(());
    }
    if let Some(referer) = header_value(request, "referer") {
        if url_matches_host(referer, host)? {
            return Ok(());
        }
        return Err("Referer header does not match Host");
    }
    // Native clients (Android/iOS/macOS/CLI/gateway) do not send browser Origin headers;
    // permit authenticated native API callers when no browser Origin is present.
    if header_value(request, "authorization")
        .is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("bearer "))
        || header_value(request, "x-nola-mobile-auth").is_some_and(|v| !v.trim().is_empty())
        || header_value(request, "x-nola-client").is_some_and(|v| !v.trim().is_empty())
        || header_value(request, "x-nola-webhook-token").is_some_and(|v| !v.trim().is_empty())
        || header_value(request, "x-webhook-secret").is_some_and(|v| !v.trim().is_empty())
    {
        return Ok(());
    }
    Err("missing Origin/Sec-Fetch-Site/Referer header on mutating request")
}

pub(super) fn parse_host_and_port(
    host: &str,
    default_port: Option<u16>,
) -> Option<(String, Option<u16>)> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        let port = if let Some(p_str) = after.strip_prefix(':') {
            Some(p_str.parse::<u16>().ok()?)
        } else if after.is_empty() {
            default_port
        } else {
            return None;
        };
        return Some((format!("[{addr}]"), port));
    }
    if let Some((h, p_str)) = trimmed.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(p) = p_str.parse::<u16>() {
                return Some((h.to_string(), Some(p)));
            }
        }
    }
    Some((trimmed.to_string(), default_port))
}

pub(super) fn url_matches_host(raw: &str, host: &str) -> Result<bool, &'static str> {
    let parsed = Url::parse(raw).map_err(|_| "invalid Origin/Referer header")?;
    let Some(origin_host) = parsed.host_str() else {
        return Err("Origin/Referer missing host");
    };
    let default_port = match parsed.scheme() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    let origin_port = parsed.port_or_known_default();
    let Some((req_host, req_port)) = parse_host_and_port(host, default_port) else {
        return Err("invalid Host header");
    };
    Ok(origin_host.eq_ignore_ascii_case(&req_host) && origin_port == req_port)
}

pub(super) fn header_value<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

pub(super) fn extract_bearer_token(request: &Request) -> Option<&str> {
    let raw = header_value(request, "authorization")?.trim();
    let (scheme, tok) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let t = tok.trim();
        (!t.is_empty()).then_some(t)
    } else {
        None
    }
}

pub(super) fn extract_cookie_value(request: &Request, cookie_name: &str) -> Option<String> {
    for h in request.headers() {
        if h.field.as_str().as_str().eq_ignore_ascii_case("cookie") {
            for pair in h.value.as_str().split(';') {
                if let Some((k, v)) = pair.trim().split_once('=') {
                    if k.trim() == cookie_name {
                        let val = v.trim();
                        if !val.is_empty() {
                            return Some(val.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

pub(super) fn is_valid_session_cookie(
    request: &Request,
    sessions: &Arc<Mutex<BTreeMap<String, i64>>>,
) -> bool {
    let Some(tok) = extract_cookie_value(request, "nola_session") else {
        return false;
    };
    let now = now_ms();
    let mut map = sessions.lock().unwrap();
    map.retain(|_, exp| *exp > now);
    map.get(&tok).is_some_and(|exp| *exp > now)
}

pub(super) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out_digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&out_digest);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MobileHmacResult {
    NotPresent,
    Valid,
    Invalid,
    ReplayedNonce,
}

pub(super) fn validate_mobile_hmac_auth(
    request: &Request,
    method_str: &str,
    url_path_and_query: &str,
    raw_body: &[u8],
    access_token: &str,
    nonces: &Arc<Mutex<BoundedNonceCache>>,
) -> MobileHmacResult {
    let Some(supplied_sig) = header_value(request, "x-nola-mobile-auth").map(str::trim) else {
        return MobileHmacResult::NotPresent;
    };
    if access_token.is_empty() || supplied_sig.is_empty() {
        return MobileHmacResult::Invalid;
    }
    let Some(ts_str) = header_value(request, "x-nola-mobile-timestamp").map(str::trim) else {
        return MobileHmacResult::Invalid;
    };
    let Some(nonce) = header_value(request, "x-nola-mobile-nonce").map(str::trim) else {
        return MobileHmacResult::Invalid;
    };
    let Some(body_sha_hdr) = header_value(request, "x-nola-mobile-body-sha256").map(str::trim)
    else {
        return MobileHmacResult::Invalid;
    };
    if nonce.is_empty() {
        return MobileHmacResult::Invalid;
    }
    let Ok(ts_secs) = ts_str.parse::<i64>() else {
        return MobileHmacResult::Invalid;
    };
    let now_secs = Utc::now().timestamp();
    if (now_secs - ts_secs).abs() > 300 {
        return MobileHmacResult::Invalid;
    }
    let actual_body_sha = sha256_hex(raw_body);
    if !ct_eq(&actual_body_sha, &body_sha_hdr.to_ascii_lowercase()) {
        return MobileHmacResult::Invalid;
    }
    let message = format!(
        "v1\n{}\n{}\n{}\n{}\n{}",
        method_str.to_ascii_uppercase(),
        url_path_and_query,
        ts_str,
        nonce,
        actual_body_sha
    );
    let mac = hmac_sha256(access_token.as_bytes(), message.as_bytes());
    let expected_sig = base64url_encode(&mac);
    if !ct_eq(&expected_sig, supplied_sig) {
        return MobileHmacResult::Invalid;
    }
    // SEC-1: Record mobile HMAC nonce ONLY AFTER signature + timestamp + body digest succeed!
    if !nonces
        .lock()
        .unwrap()
        .record_if_fresh(format!("mobile:{nonce}"))
    {
        return MobileHmacResult::ReplayedNonce;
    }
    MobileHmacResult::Valid
}

/// Returns `(authenticated, replayed_mobile_nonce)`.
pub(super) fn authenticate_request(
    request: &Request,
    method_str: &str,
    full_url: &str,
    raw_body: &[u8],
    access_token: &str,
    sessions: &Arc<Mutex<BTreeMap<String, i64>>>,
    nonces: &Arc<Mutex<BoundedNonceCache>>,
) -> (bool, bool) {
    // Always validate mobile HMAC + replay if the header is present!
    // Fail closed if an explicit X-Nola-Mobile-Auth proof fails verification.
    match validate_mobile_hmac_auth(
        request,
        method_str,
        full_url,
        raw_body,
        access_token,
        nonces,
    ) {
        MobileHmacResult::Valid => return (true, false),
        MobileHmacResult::ReplayedNonce => return (false, true),
        MobileHmacResult::Invalid => return (false, false),
        MobileHmacResult::NotPresent => {}
    }
    if is_valid_session_cookie(request, sessions) {
        return (true, false);
    }
    if let Some(bearer) = extract_bearer_token(request) {
        if ct_eq(bearer, access_token) {
            return (true, false);
        }
        let now = now_ms();
        let map = sessions.lock().unwrap();
        if map.get(bearer).is_some_and(|exp| *exp > now) {
            return (true, false);
        }
    }
    (false, false)
}

pub(super) fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Implicit loopback trust applies ONLY to direct local Web UI requests on loopback
/// when `NOLA_WEB_ACCESS_TOKEN` is not set. It NEVER applies to `/api/mobile/*`
/// (paired mobile/remote host contract) or to requests supplying explicit
/// authentication headers (`Authorization` or `X-Nola-Mobile-Auth`).
pub(super) fn compute_local_trust(
    loopback: bool,
    env_token_override: bool,
    raw_path: &str,
    has_explicit_auth: bool,
) -> bool {
    let is_mobile_api = raw_path == "/api/mobile" || raw_path.starts_with("/api/mobile/");
    loopback && !env_token_override && !is_mobile_api && !has_explicit_auth
}

pub(super) fn is_wildcard_bind_host(host: &str) -> bool {
    matches!(host.trim(), "0.0.0.0" | "::" | "[::]")
}

pub(super) fn resolve_advertised_origin(host: &str, bound_port: u16) -> String {
    let trimmed = host.trim();
    if is_wildcard_bind_host(trimmed) {
        let ip = crate::lan_discovery::select_best_lan_ipv4()
            .unwrap_or(std::net::Ipv4Addr::LOCALHOST);
        return format!("http://{ip}:{bound_port}");
    }
    let host_part = if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    };
    format!("http://{host_part}:{bound_port}")
}

pub(super) fn server_started_handshake_full(
    host: &str,
    bound_port: u16,
    host_id: &str,
    access_token: &str,
    credentials_path: &Path,
) -> Value {
    let origin = resolve_advertised_origin(host, bound_port);
    json!({
        "type": "server.started",
        "protocol_version": 1,
        "loopback": is_loopback_host(host),
        "bind_host": host,
        "origin": origin,
        "client_api": format!("{origin}/api/mobile"),
        "host_id": host_id,
        "access_token": access_token,
        "credentials_path": credentials_path.display().to_string(),
        "clientAPI": {
            "path": "/api/mobile"
        }
    })
}

#[cfg(test)]
pub(super) fn server_started_handshake(host: &str, bound_port: u16) -> Value {
    server_started_handshake_full(
        host,
        bound_port,
        "nola-host-0000000000000000",
        "test-token",
        Path::new("/tmp/mobile-access-token"),
    )
}

fn native_browser_host_config_path() -> PathBuf {
    if let Ok(cfg) = std::env::var("NOLA_NATIVE_BROWSER_CONFIG") {
        let trimmed = cfg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(nola_home) = std::env::var("NOLA_HOME") {
        let trimmed = nola_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("native_browser_host.json");
        }
    }
    default_home_dir().join(".nola/native_browser_host.json")
}

fn load_native_browser_host_file_token() -> Option<String> {
    let path = native_browser_host_config_path();
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("token")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// Fail-closed validation for Chrome Native Browser Extension host routes:
/// accepts tokens configured via `NOLA_NATIVE_BROWSER_TOKEN`, SQLite KV `native_browser_token`,
/// or `~/.nola/native_browser_host.json` (`token` field), matched against `X-Nola-Browser-Token`,
/// `X-Nola-Native-Browser-Token`, or `Authorization: Bearer <token>`.
pub fn validate_native_browser_token_with_store(
    request: &Request,
    store: Option<&nola_store::Store>,
) -> bool {
    let mut expected_tokens: Vec<String> = Vec::new();
    if let Ok(v) = std::env::var("NOLA_NATIVE_BROWSER_TOKEN") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            expected_tokens.push(trimmed.to_string());
        }
    }
    if let Some(st) = store {
        if let Ok(Some(val)) = st.get_kv("native_browser_token") {
            if let Some(tok) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if !expected_tokens.iter().any(|t| ct_eq(t, tok)) {
                    expected_tokens.push(tok.to_string());
                }
            }
        }
    }
    if let Some(file_tok) = load_native_browser_host_file_token() {
        if !expected_tokens.iter().any(|t| ct_eq(t, &file_tok)) {
            expected_tokens.push(file_tok);
        }
    }
    if expected_tokens.is_empty() {
        return false;
    }
    let supplied = header_value(request, "x-nola-browser-token")
        .or_else(|| header_value(request, "x-nola-native-browser-token"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| extract_bearer_token(request));
    match supplied {
        Some(tok) => expected_tokens.iter().any(|exp| ct_eq(tok, exp)),
        None => false,
    }
}

/// Fail-closed validation for Chrome Native Browser Extension host routes without a `Store` handle.
pub fn validate_native_browser_token(request: &Request) -> bool {
    validate_native_browser_token_with_store(request, None)
}

pub(super) fn method_as_str(m: &Method) -> &'static str {
    match m {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
        Method::Connect => "CONNECT",
        Method::Options => "OPTIONS",
        Method::Trace => "TRACE",
        Method::Patch => "PATCH",
        Method::NonStandard(_) => "NONSTANDARD",
    }
}

pub(super) fn read_raw_body(req: &mut Request) -> Result<Vec<u8>, &'static str> {
    if matches!(req.method(), Method::Get | Method::Head | Method::Options) {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    let _ = req
        .as_reader()
        .take(MAX_HTTP_BODY_BYTES + 1)
        .read_to_end(&mut bytes);
    if bytes.len() as u64 > MAX_HTTP_BODY_BYTES {
        return Err("payload_too_large");
    }
    Ok(bytes)
}

pub(super) fn parse_json_or_empty(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return json!({});
    }
    serde_json::from_slice(bytes).unwrap_or_else(|_| json!({}))
}

pub(super) fn unwrap_input_envelope(body: &Value) -> Value {
    body.get("input")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| body.clone())
}

pub(super) fn wants_mobile_crypto(req: &Request) -> bool {
    header_value(req, "x-nola-mobile-crypto")
        .map(str::trim)
        .is_some_and(|v| v.eq_ignore_ascii_case("aes-gcm-v1"))
}

pub(super) fn maybe_decrypt_mobile_body(
    raw_body: &[u8],
    access_token: &str,
) -> Result<Value, String> {
    let val: Value = serde_json::from_slice(raw_body)
        .map_err(|e| format!("invalid JSON in encrypted mobile body: {e}"))?;
    let is_envelope = val.get("v").and_then(|v| v.as_i64()) == Some(1)
        && val
            .get("alg")
            .and_then(|v| v.as_str())
            .is_some_and(|a| a.eq_ignore_ascii_case("AES-256-GCM"))
        && val.get("nonce").and_then(|v| v.as_str()).is_some()
        && val.get("ciphertext").and_then(|v| v.as_str()).is_some()
        && val.get("tag").and_then(|v| v.as_str()).is_some();
    if !is_envelope {
        return Err("expected AES-256-GCM v1 mobile crypto envelope".into());
    }
    decrypt_mobile_json_envelope(&val, access_token)
}

pub(super) fn encode_sse_frame_with<F>(
    frame: &Value,
    crypto_tok: Option<&str>,
    encryptor: F,
) -> Vec<u8>
where
    F: FnOnce(&Value, &str) -> Result<Value, String>,
{
    if let Some(tok) = crypto_tok {
        return match encryptor(frame, tok) {
            Ok(mut env) => {
                if let Some(map) = env.as_object_mut() {
                    map.insert("type".into(), json!("encrypted"));
                }
                format!("data: {env}\n\n").into_bytes()
            }
            Err(_) => {
                // Fail closed: never emit plaintext SSE frames when mobile encryption was requested.
                b"data: {\"type\":\"error\",\"code\":\"encryption_failed\",\"error\":\"encryption_failed\"}\n\n".to_vec()
            }
        };
    }
    format!("data: {frame}\n\n").into_bytes()
}

pub(super) fn encode_sse_frame(frame: &Value, crypto_tok: Option<&str>) -> Vec<u8> {
    encode_sse_frame_with(frame, crypto_tok, encrypt_mobile_json_envelope)
}

pub(super) fn maybe_encrypt_api_payload_with<F>(
    value: &Value,
    encrypt_for_token: Option<&str>,
    encryptor: F,
) -> Result<Value, String>
where
    F: FnOnce(&Value, &str) -> Result<Value, String>,
{
    if let Some(tok) = encrypt_for_token {
        let mut env = encryptor(value, tok)?;
        if let Some(map) = env.as_object_mut() {
            map.insert("type".into(), json!("encrypted"));
        }
        return Ok(env);
    }
    Ok(value.clone())
}

pub(super) fn maybe_encrypt_api_payload(
    value: &Value,
    encrypt_for_token: Option<&str>,
) -> Result<Value, String> {
    maybe_encrypt_api_payload_with(value, encrypt_for_token, encrypt_mobile_json_envelope)
}

fn looks_like_machine_error_code(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn default_code_for_http_status(status: u16) -> &'static str {
    match status {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        408 => "network_timeout",
        409 => "conflict",
        429 => "rate_limited",
        499 => "cancelled",
        502 => "upstream_error",
        503 => "network_error",
        504 => "gateway_timeout",
        500..=599 => "internal_error",
        _ => "bad_request",
    }
}

fn derive_canonical_error_from_http(
    status: u16,
    map: &serde_json::Map<String, Value>,
) -> CanonicalError {
    let code_val = map
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let error_obj = map.get("error").and_then(Value::as_object);
    let error_str = map
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let nested_code = error_obj
        .and_then(|o| o.get("code"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let nested_msg = error_obj
        .and_then(|o| o.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let message_val = map
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let raw_code = code_val
        .or(nested_code)
        .or_else(|| error_str.filter(|e| looks_like_machine_error_code(e)))
        .unwrap_or_else(|| default_code_for_http_status(status));

    let user_message = message_val
        .or(nested_msg)
        .or(error_str)
        .or(code_val)
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("HTTP {status}"));

    let mut ce = CanonicalError::from_code(raw_code, user_message).with_http_status(status);
    // When `from_code` fell back to generic `Internal` for an unrecognized custom code,
    // refine category/retryability/recovery_action from the HTTP status code.
    if ce.category == ErrorCategory::Internal && status != 500 {
        let (cat, retryable, action) = match status {
            400 | 422 => (ErrorCategory::Validation, false, RecoveryAction::EditAndRetry),
            401 | 403 => (ErrorCategory::Auth, false, RecoveryAction::Reauthenticate),
            404 => (ErrorCategory::NotFound, false, RecoveryAction::RefreshState),
            409 => (ErrorCategory::Conflict, false, RecoveryAction::RefreshState),
            429 => (ErrorCategory::RateLimit, true, RecoveryAction::WaitAndRetry),
            499 => (ErrorCategory::Cancelled, false, RecoveryAction::None),
            502 => (ErrorCategory::Upstream, true, RecoveryAction::Retry),
            503 | 504 => (ErrorCategory::Network, true, RecoveryAction::CheckNetwork),
            _ => (ce.category, ce.retryable, ce.recovery_action),
        };
        ce.category = cat;
        ce.retryable = retryable;
        ce.recovery_action = action;
    }
    ce
}

pub(super) fn enrich_api_error_payload(status: u16, value: &Value) -> Value {
    if status < 400 {
        return value.clone();
    }
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    if map.contains_key("error_detail") {
        return value.clone();
    }
    let ce = derive_canonical_error_from_http(status, map);
    let mut enriched = map.clone();
    if let Ok(detail) = serde_json::to_value(&ce) {
        enriched.insert("error_detail".to_string(), detail);
    }
    Value::Object(enriched)
}

#[allow(dead_code)]
pub(super) fn respond_api_error(
    req: Request,
    err: &CanonicalError,
    encrypt_for_token: Option<&str>,
) -> std::io::Result<()> {
    let payload = json!({
        "ok": false,
        "code": err.code,
        "error": err.code,
        "message": err.user_message,
        "error_detail": err,
    });
    respond_api_json(req, err.default_http_status(), &payload, encrypt_for_token)
}

pub(super) fn reply_ok(req: Request, value: &Value, tok: Option<&str>) {
    let _ = respond_api_json(req, 200, value, tok);
}

pub(super) fn reply_err(req: Request, status: u16, code: &str, tok: Option<&str>) {
    let _ = respond_api_json(req, status, &json!({"error": code}), tok);
}

pub(super) fn reply_err_msg(
    req: Request,
    status: u16,
    code: &str,
    msg: impl Into<Value>,
    tok: Option<&str>,
) {
    let _ = respond_api_json(req, status, &json!({"error": code, "message": msg.into()}), tok);
}

pub(super) fn respond_api_json(
    req: Request,
    status: u16,
    value: &Value,
    encrypt_for_token: Option<&str>,
) -> std::io::Result<()> {
    let enriched = enrich_api_error_payload(status, value);
    match maybe_encrypt_api_payload(&enriched, encrypt_for_token) {
        Ok(body) => respond_json(req, status, &body),
        Err(_) => respond_json(
            req,
            500,
            &json!({"ok": false, "code": "encryption_failed", "error": "encryption_failed"}),
        ),
    }
}

pub(super) fn respond_api_json_with_headers(
    req: Request,
    status: u16,
    value: &Value,
    extra_headers: Vec<Header>,
    encrypt_for_token: Option<&str>,
) -> std::io::Result<()> {
    let enriched = enrich_api_error_payload(status, value);
    match maybe_encrypt_api_payload(&enriched, encrypt_for_token) {
        Ok(body) => respond_json_with_headers(req, status, &body, extra_headers),
        Err(_) => respond_json_with_headers(
            req,
            500,
            &json!({"ok": false, "code": "encryption_failed", "error": "encryption_failed"}),
            extra_headers,
        ),
    }
}

pub(super) fn respond_json_with_headers(
    req: Request,
    status: u16,
    value: &Value,
    extra_headers: Vec<Header>,
) -> std::io::Result<()> {
    let data = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let ct = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    let mut resp = Response::from_data(data)
        .with_status_code(StatusCode(status))
        .with_header(ct);
    for h in extra_headers {
        resp = resp.with_header(h);
    }
    req.respond(resp)
}

// --- One-Time Mobile-to-Web Handoff Grants ---

pub(super) const HANDOFF_TTL_SECS: u64 = 60;
pub(super) const MAX_HANDOFF_GRANTS: usize = 64;

pub(super) struct HandoffGrant {
    pub(super) target: String,
    pub(super) created_at: Instant,
    pub(super) expires_at: Instant,
}

pub(super) fn safe_handoff_target(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('/')
        && !trimmed.starts_with("//")
        && !trimmed.contains('\\')
        && !trimmed
            .bytes()
            .any(|b| !b.is_ascii() || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        trimmed.to_string()
    } else {
        "/settings".to_string()
    }
}

pub(super) fn mint_web_handoff(
    handoffs: &Mutex<HashMap<String, HandoffGrant>>,
    raw_target: &str,
    now: Instant,
) -> (String, String) {
    let safe_target = safe_handoff_target(raw_target);
    let raw_code = generate_hex_token_32();
    let digest = sha256_hex(raw_code.as_bytes());
    let mut map = handoffs.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, g| g.expires_at > now);
    while map.len() >= MAX_HANDOFF_GRANTS {
        let Some(oldest) = map
            .iter()
            .min_by_key(|(_, g)| g.created_at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(
        digest,
        HandoffGrant {
            target: safe_target.clone(),
            created_at: now,
            expires_at: now + Duration::from_secs(HANDOFF_TTL_SECS),
        },
    );
    (raw_code, safe_target)
}

pub(super) fn consume_web_handoff(
    handoffs: &Mutex<HashMap<String, HandoffGrant>>,
    raw_code: &str,
    now: Instant,
) -> Option<String> {
    let trimmed = raw_code.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return None;
    }
    let digest = sha256_hex(trimmed.as_bytes());
    let mut map = handoffs.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, g| g.expires_at > now);
    map.remove(&digest)
        .filter(|g| g.expires_at > now)
        .map(|g| g.target)
}

pub(super) fn issue_browser_session(sessions: &Mutex<BTreeMap<String, i64>>) -> String {
    let session_tok = generate_hex_token_32();
    let expiry = now_ms().saturating_add(SESSION_TTL_MS);
    let mut map = sessions.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    map.retain(|_, exp| *exp > now);
    while map.len() >= MAX_SESSIONS {
        if let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, exp)| **exp)
            .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        } else {
            break;
        }
    }
    map.insert(session_tok.clone(), expiry);
    session_tok
}

// --- OAuth PKCE / Device-Code Flow State ---

#[derive(Debug, Clone)]
pub(super) struct OAuthFlowState {
    pub(super) request_id: String,
    pub(super) account_id: String,
    pub(super) provider: String,
    pub(super) method: i64,
    pub(super) state: String,
    pub(super) csrf_state: String,
    pub(super) code_challenge: String,
    pub(super) authorization_url: Option<String>,
    pub(super) verification_url: Option<String>,
    pub(super) user_code: Option<String>,
    pub(super) callback_mode: Option<String>,
    pub(super) instructions: Option<String>,
    pub(super) poll_interval_seconds: Option<u64>,
    pub(super) cancellation_confirmed: Option<bool>,
    pub(super) expires_at_ms: i64,
}

pub(super) fn generate_pkce_pair() -> (String, String) {
    let verifier = base64url_encode(&random_bytes_32());
    let challenge = base64url_encode(&Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

// =============================================================================
// Self-contained RFC 4648 Base64/Base64URL + NIST AES-256-GCM (`aes-gcm-v1`)
// =============================================================================

pub(super) const B64_STD: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(super) fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_STD[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_STD[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_STD[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_STD[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(super) fn base64url_encode(input: &[u8]) -> String {
    base64_encode(input)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

pub(super) fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut vals: Vec<u8> = Vec::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' => vals.push(b - b'A'),
            b'a'..=b'z' => vals.push(b - b'a' + 26),
            b'0'..=b'9' => vals.push(b - b'0' + 52),
            b'+' | b'-' => vals.push(62),
            b'/' | b'_' => vals.push(63),
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => {}
            _ => return Err(format!("invalid base64 byte: 0x{b:02x}")),
        }
    }
    if vals.len() % 4 == 1 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    for chunk in vals.chunks(4) {
        match chunk.len() {
            4 => {
                let n = ((chunk[0] as u32) << 18)
                    | ((chunk[1] as u32) << 12)
                    | ((chunk[2] as u32) << 6)
                    | (chunk[3] as u32);
                out.push(((n >> 16) & 0xff) as u8);
                out.push(((n >> 8) & 0xff) as u8);
                out.push((n & 0xff) as u8);
            }
            3 => {
                let n = ((chunk[0] as u32) << 18)
                    | ((chunk[1] as u32) << 12)
                    | ((chunk[2] as u32) << 6);
                out.push(((n >> 16) & 0xff) as u8);
                out.push(((n >> 8) & 0xff) as u8);
            }
            2 => {
                let n = ((chunk[0] as u32) << 18) | ((chunk[1] as u32) << 12);
                out.push(((n >> 16) & 0xff) as u8);
            }
            _ => {}
        }
    }
    Ok(out)
}

pub(super) fn aes256_gcm_encrypt_checked(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(Vec<u8>, [u8; 16]), String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut ct = plaintext.to_vec();
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(nonce), aad, &mut ct)
        .map_err(|_| "aes-gcm encryption failed".to_string())?;
    let mut tag_bytes = [0u8; 16];
    tag_bytes.copy_from_slice(tag.as_slice());
    Ok((ct, tag_bytes))
}

#[cfg(test)]
pub(super) fn aes256_gcm_encrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    aes256_gcm_encrypt_checked(key, nonce, aad, plaintext)
        .expect("aes256_gcm_encrypt failed on valid input")
}

pub(super) fn aes256_gcm_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
    expected_tag: &[u8; 16],
) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut pt = ciphertext.to_vec();
    cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(nonce),
            aad,
            &mut pt,
            Tag::from_slice(expected_tag),
        )
        .map_err(|_| "aes-gcm tag verification failed".to_string())?;
    Ok(pt)
}

pub(super) fn derive_mobile_crypto_key(token: &str) -> [u8; 32] {
    let digest = Sha256::digest(token.as_bytes());
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

pub(super) fn encrypt_mobile_json_envelope(value: &Value, token: &str) -> Result<Value, String> {
    if token.is_empty() {
        return Err("mobile crypto token must not be empty".into());
    }
    let plaintext = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let key = derive_mobile_crypto_key(token);
    let nonce = random_nonce_12()?;
    let (ct, tag) = aes256_gcm_encrypt_checked(&key, &nonce, MOBILE_CRYPTO_AAD, &plaintext)?;
    Ok(json!({
        "v": 1,
        "alg": "AES-256-GCM",
        "nonce": base64url_encode(&nonce),
        "ciphertext": base64url_encode(&ct),
        "tag": base64url_encode(&tag)
    }))
}

pub(super) fn decrypt_mobile_json_envelope(envelope: &Value, token: &str) -> Result<Value, String> {
    let nonce_bytes = base64_decode(
        envelope
            .get("nonce")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing nonce".to_string())?,
    )?;
    if nonce_bytes.len() != 12 {
        return Err("invalid aes-gcm nonce length".into());
    }
    let ct = base64_decode(
        envelope
            .get("ciphertext")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing ciphertext".to_string())?,
    )?;
    let tag_bytes = base64_decode(
        envelope
            .get("tag")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing tag".to_string())?,
    )?;
    if tag_bytes.len() != 16 {
        return Err("invalid aes-gcm tag length".into());
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&nonce_bytes);
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&tag_bytes);
    let key = derive_mobile_crypto_key(token);
    let pt = aes256_gcm_decrypt(&key, &nonce, MOBILE_CRYPTO_AAD, &ct, &tag)?;
    serde_json::from_slice(&pt).map_err(|e| format!("invalid decrypted JSON: {e}"))
}
