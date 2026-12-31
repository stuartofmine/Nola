// SPDX-License-Identifier: AGPL-3.0-only
//! MCP OAuth 2.1 PKCE, RFC 9728/8414 metadata discovery, RFC 7591 dynamic client
//! registration, interactive loopback authorization-code flow, and single-flight
//! token refresh wired directly to `nola-store::Vault`.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use nola_store::Vault;
use nola_types::now_ms;
use reqwest::blocking::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::common::{
    is_loopback_url, non_empty_str, parse_http_request_line, read_bounded_json, read_error_snippet,
    read_http_header_block, trim_non_empty, write_http_response, KeyedLocks,
};
use crate::McpError;

/// Default maximum time to wait for the user's browser to hit the loopback OAuth callback.
pub const DEFAULT_OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_OAUTH_RESPONSE_BYTES: u64 = 256 * 1024;
const MAX_OAUTH_CALLBACK_HEADER_BYTES: usize = 16 * 1024;
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PkceChallenge {
    pub verifier: String,
    pub challenge: String,
    pub method: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub allow_loopback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
}

/// Discovered OAuth 2.1 authorization server metadata (RFC 9728 + RFC 8414).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub registration_endpoint: Option<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
    #[serde(default)]
    pub code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    pub resource: Option<String>,
}

/// RFC 7591 Dynamic Client Registration response payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicClientRegistration {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub client_id_issued_at: Option<i64>,
    #[serde(default)]
    pub client_secret_expires_at: Option<i64>,
}

fn is_disallowed_oauth_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                return !allow_loopback;
            }
            let o = v4.octets();
            v4.is_private()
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
            if v6.is_loopback() {
                return !allow_loopback;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_disallowed_oauth_ip(IpAddr::V4(v4), allow_loopback);
            }
            let segs = v6.segments();
            v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (segs[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
        }
    }
}

fn parse_validated_url(
    raw_url: &str,
    label: &str,
    allow_loopback: bool,
    forbid_shell_meta: bool,
) -> Result<Url, McpError> {
    let has_forbidden_char = raw_url.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || (forbid_shell_meta
                && matches!(
                    c,
                    '"' | '\'' | '`' | '$' | '|' | ';' | '<' | '>' | '\\' | '^' | '!'
                ))
    });
    if (forbid_shell_meta && raw_url.is_empty()) || has_forbidden_char {
        return Err(McpError::OAuth(format!(
            "{label} contains forbidden whitespace, control, or shell-meta characters"
        )));
    }
    let parsed = Url::parse(raw_url)
        .map_err(|e| McpError::OAuth(format!("invalid {label} '{raw_url}': {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(McpError::OAuth(format!(
            "{label} must not embed credentials"
        )));
    }
    if parsed.fragment().is_some() {
        return Err(McpError::OAuth(format!(
            "{label} must not include a fragment"
        )));
    }
    let target_is_loopback = is_loopback_url(raw_url);
    match parsed.scheme() {
        "https" => {}
        "http" if allow_loopback && target_is_loopback => {}
        "http" => {
            return Err(McpError::OAuth(format!(
                "{label} '{raw_url}' must use https"
            )));
        }
        other => {
            return Err(McpError::OAuth(format!(
                "{label} scheme '{other}' is forbidden"
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(McpError::OAuth(format!("{label} missing host")));
    }
    Ok(parsed)
}

/// Validate an OAuth endpoint URL against SSRF targets and return DNS-pinned socket addresses.
/// Remote (non-loopback) targets require HTTPS and block loopback, private, link-local,
/// CGNAT, and cloud metadata addresses. Loopback targets are only allowed when `allow_loopback`
/// is true (e.g. local dev MCP servers or loopback tests).
fn validate_oauth_url(
    raw_url: &str,
    allow_loopback: bool,
) -> Result<(Url, String, Vec<SocketAddr>), McpError> {
    let parsed = parse_validated_url(raw_url, "oauth endpoint", allow_loopback, false)?;
    let host_str = parsed
        .host_str()
        .ok_or_else(|| McpError::OAuth("oauth url missing host".into()))?;
    let host_lc = host_str.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        host_lc.as_str(),
        "metadata.google.internal" | "metadata.goog" | "169.254.169.254"
    ) {
        return Err(McpError::OAuth(format!(
            "blocked SSRF target: cloud metadata host '{host_str}'"
        )));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let (host, addrs): (String, Vec<SocketAddr>) = match parsed.host() {
        Some(Host::Ipv4(v4)) => (v4.to_string(), vec![SocketAddr::new(IpAddr::V4(v4), port)]),
        Some(Host::Ipv6(v6)) => (v6.to_string(), vec![SocketAddr::new(IpAddr::V6(v6), port)]),
        Some(Host::Domain(dom)) => {
            let resolved: Vec<SocketAddr> = (dom, port)
                .to_socket_addrs()
                .map_err(|e| McpError::OAuth(format!("dns resolution failed for '{dom}': {e}")))?
                .collect();
            (dom.to_string(), resolved)
        }
        None => return Err(McpError::OAuth("oauth url missing host".into())),
    };
    if addrs.is_empty() {
        return Err(McpError::OAuth(format!(
            "dns returned no addresses for '{host}'"
        )));
    }
    for addr in &addrs {
        if is_disallowed_oauth_ip(addr.ip(), allow_loopback) {
            return Err(McpError::OAuth(format!(
                "blocked SSRF target: '{host}' resolved to disallowed address {}",
                addr.ip()
            )));
        }
    }
    Ok((parsed, host, addrs))
}

/// Strictly validate a URL before passing it to an interactive browser launcher or UI prompt.
/// Enforces `https://` (or `http://` ONLY for loopback `127.0.0.1` / `::1` / `localhost`),
/// forbids embedded credentials, fragments, control characters, whitespace, and shell-injection
/// characters (`"`, `'`, `` ` ``, `$`, `|`, `;`, `<`, `>`, `\`, `^`, `!`), defending against
/// browser-launcher command injection (e.g. Windows/WSL shell-expanded OAuth URLs).
pub fn validate_browser_launch_url(raw_url: &str) -> Result<Url, McpError> {
    parse_validated_url(raw_url, "browser launch url", true, true)
}

fn build_pinned_oauth_client(
    raw_url: &str,
    allow_loopback: bool,
) -> Result<(Client, Url), McpError> {
    let (parsed, host, addrs) = validate_oauth_url(raw_url, allow_loopback)?;
    let mut builder = Client::builder()
        .timeout(OAUTH_HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs);
    if is_loopback_url(raw_url) {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| McpError::OAuth(e.to_string()))?;
    Ok((client, parsed))
}

fn send_oauth_json_request(req: RequestBuilder, op: &str) -> Result<Value, McpError> {
    let resp = req
        .header("accept", "application/json")
        .send()
        .map_err(|e| McpError::OAuth(format!("{op} failed: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let snippet = read_error_snippet(resp, MAX_OAUTH_RESPONSE_BYTES, 240);
        return Err(McpError::OAuth(format!(
            "{op} returned HTTP {status}: {snippet}"
        )));
    }
    read_bounded_json(resp, MAX_OAUTH_RESPONSE_BYTES, "oauth", McpError::OAuth)
}

fn origin_of(url: &Url) -> Result<String, McpError> {
    let host = url
        .host_str()
        .ok_or_else(|| McpError::OAuth("url missing host".into()))?;
    Ok(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

fn well_known_candidates(base: &Url, well_known_name: &str) -> Result<Vec<String>, McpError> {
    let origin = origin_of(base)?;
    let trimmed_path = base.path().trim_end_matches('/');
    let mut out = Vec::new();
    if !trimmed_path.is_empty() && trimmed_path != "/" {
        out.push(format!("{origin}/.well-known/{well_known_name}{trimmed_path}"));
    }
    out.push(format!("{origin}/.well-known/{well_known_name}"));
    Ok(out)
}

fn fetch_well_known_json(
    candidates: &[String],
    allow_loopback: bool,
    ignore_non_success_status: bool,
) -> Result<Option<Value>, McpError> {
    let mut last_err: Option<McpError> = None;
    for candidate in candidates {
        let (client, parsed) = build_pinned_oauth_client(candidate, allow_loopback)?;
        let resp = match client
            .get(parsed)
            .header("accept", "application/json")
            .send()
        {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(McpError::OAuth(format!(
                    "oauth metadata GET '{candidate}' failed: {e}"
                )));
                continue;
            }
        };
        if !resp.status().is_success() {
            if ignore_non_success_status || resp.status().as_u16() == 404 {
                continue;
            }
            last_err = Some(McpError::OAuth(format!(
                "oauth metadata GET '{candidate}' returned HTTP {}",
                resp.status()
            )));
            continue;
        }
        return Ok(Some(read_bounded_json(
            resp,
            MAX_OAUTH_RESPONSE_BYTES,
            "oauth",
            McpError::OAuth,
        )?));
    }
    if let Some(err) = last_err {
        return Err(err);
    }
    Ok(None)
}

fn string_list(val: &Value, key: &str) -> Vec<String> {
    val.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| trim_non_empty(v.as_str()))
        .map(ToString::to_string)
        .collect()
}

/// Discover OAuth 2.1 metadata for an MCP server by probing
/// `/.well-known/oauth-protected-resource` (RFC 9728) and
/// `/.well-known/oauth-authorization-server` (RFC 8414) with SSRF validation.
pub fn discover_oauth_metadata(server_url: &str) -> Result<OAuthMetadata, McpError> {
    let allow_loopback = is_loopback_url(server_url);
    let (parsed_server, _, _) = validate_oauth_url(server_url, allow_loopback)?;

    // Step 1: RFC 9728 Protected Resource Metadata (optional if server only exposes RFC 8414)
    let prm_candidates = well_known_candidates(&parsed_server, "oauth-protected-resource")?;
    let prm = fetch_well_known_json(&prm_candidates, allow_loopback, true)?;

    let prm_scopes = prm
        .as_ref()
        .map(|v| string_list(v, "scopes_supported"))
        .unwrap_or_default();
    let prm_resource = match prm.as_ref().and_then(|v| non_empty_str(v, "resource")) {
        Some(res) => {
            let parsed_res = Url::parse(&res)
                .map_err(|e| McpError::OAuth(format!("invalid RFC 9728 resource '{res}': {e}")))?;
            let same_origin = parsed_res.scheme() == parsed_server.scheme()
                && parsed_res.host_str() == parsed_server.host_str()
                && parsed_res.port_or_known_default() == parsed_server.port_or_known_default();
            let res_path = parsed_res.path().trim_end_matches('/');
            let srv_path = parsed_server.path().trim_end_matches('/');
            let path_matches = res_path.is_empty()
                || srv_path == res_path
                || srv_path.starts_with(&format!("{res_path}/"));
            if !same_origin || !path_matches {
                return Err(McpError::OAuth(format!(
                    "RFC 9728 protected resource '{res}' does not match MCP server '{parsed_server}'"
                )));
            }
            Some(res)
        }
        None => None,
    };
    let first_as = prm
        .as_ref()
        .and_then(|v| string_list(v, "authorization_servers").into_iter().next());
    let auth_server_url = match first_as {
        Some(url) => validate_oauth_url(&url, allow_loopback)?.0,
        None => Url::parse(&origin_of(&parsed_server)?).map_err(|e| McpError::OAuth(e.to_string()))?,
    };

    // Step 2: RFC 8414 Authorization Server Metadata
    let as_candidates = well_known_candidates(&auth_server_url, "oauth-authorization-server")?;
    let as_meta = fetch_well_known_json(&as_candidates, allow_loopback, false)?.ok_or_else(|| {
        McpError::OAuth(format!(
            "authorization server metadata not found at /.well-known/oauth-authorization-server for '{auth_server_url}'"
        ))
    })?;

    let authorization_endpoint = non_empty_str(&as_meta, "authorization_endpoint")
        .ok_or_else(|| McpError::OAuth("oauth metadata missing authorization_endpoint".into()))?;
    let token_endpoint = non_empty_str(&as_meta, "token_endpoint")
        .ok_or_else(|| McpError::OAuth("oauth metadata missing token_endpoint".into()))?;
    let registration_endpoint = non_empty_str(&as_meta, "registration_endpoint");

    // SSRF-validate all discovered endpoints against the original server's loopback policy
    validate_oauth_url(&authorization_endpoint, allow_loopback)?;
    validate_oauth_url(&token_endpoint, allow_loopback)?;
    if let Some(reg) = registration_endpoint.as_deref() {
        validate_oauth_url(reg, allow_loopback)?;
    }

    let expected_issuer = auth_server_url.as_str().trim_end_matches('/');
    let issuer = match non_empty_str(&as_meta, "issuer") {
        Some(iss) => {
            if iss.trim_end_matches('/') != expected_issuer {
                return Err(McpError::OAuth(format!(
                    "RFC 8414 issuer '{iss}' does not match authorization server '{expected_issuer}'"
                )));
            }
            iss
        }
        None => expected_issuer.to_string(),
    };
    let mut scopes_supported = string_list(&as_meta, "scopes_supported");
    if scopes_supported.is_empty() {
        scopes_supported = prm_scopes;
    }
    let code_challenge_methods_supported = string_list(&as_meta, "code_challenge_methods_supported");
    if !code_challenge_methods_supported.is_empty()
        && !code_challenge_methods_supported.iter().any(|m| m == "S256")
    {
        return Err(McpError::OAuth(
            "authorization server metadata does not advertise required PKCE S256 support".into(),
        ));
    }

    Ok(OAuthMetadata {
        issuer,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        scopes_supported,
        code_challenge_methods_supported,
        resource: prm_resource,
    })
}

/// Perform RFC 7591 Dynamic Client Registration (DCR) at `registration_endpoint`.
pub fn register_dynamic_client(
    registration_endpoint: &str,
    redirect_uri: &str,
    client_name: &str,
    allow_loopback: bool,
) -> Result<DynamicClientRegistration, McpError> {
    let (client, parsed) = build_pinned_oauth_client(registration_endpoint, allow_loopback)?;
    let body = json!({
        "client_name": client_name,
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    let json_val = send_oauth_json_request(
        client
            .post(parsed)
            .header("content-type", "application/json")
            .json(&body),
        "dynamic client registration",
    )?;
    let client_id = non_empty_str(&json_val, "client_id")
        .ok_or_else(|| McpError::OAuth("DCR response missing non-empty client_id".into()))?;
    Ok(DynamicClientRegistration {
        client_id,
        client_secret: non_empty_str(&json_val, "client_secret"),
        client_id_issued_at: json_val.get("client_id_issued_at").and_then(Value::as_i64),
        client_secret_expires_at: json_val
            .get("client_secret_expires_at")
            .and_then(Value::as_i64),
    })
}

fn request_token_set<'a>(
    token_endpoint: &str,
    client_id: &'a str,
    client_secret: Option<&'a str>,
    mut form: Vec<(&'a str, &'a str)>,
    fallback_refresh_token: Option<String>,
    resource: Option<&'a str>,
    allow_loopback: bool,
    op: &str,
) -> Result<OAuthTokenSet, McpError> {
    let request_started_ms = now_ms();
    let (client, parsed) = build_pinned_oauth_client(token_endpoint, allow_loopback)?;
    let cleaned_secret = trim_non_empty(client_secret);
    let cleaned_resource = trim_non_empty(resource);
    form.push(("client_id", client_id));
    if let Some(secret) = cleaned_secret {
        form.push(("client_secret", secret));
    }
    if let Some(res) = cleaned_resource {
        form.push(("resource", res));
    }
    let body = send_oauth_json_request(client.post(parsed).form(&form), op)?;
    let access_token = non_empty_str(&body, "access_token")
        .ok_or_else(|| McpError::OAuth(format!("{op} response missing non-empty access_token")))?;
    let refresh_token = non_empty_str(&body, "refresh_token").or(fallback_refresh_token);
    let expires_at_ms = body
        .get("expires_in")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .filter(|&secs| secs > 0)
        .map(|secs| request_started_ms.saturating_add(secs.saturating_mul(1000)));
    Ok(OAuthTokenSet {
        access_token,
        refresh_token,
        token_endpoint: token_endpoint.to_string(),
        client_id: client_id.to_string(),
        client_secret: cleaned_secret.map(ToString::to_string),
        expires_at_ms,
        allow_loopback,
        resource: cleaned_resource.map(ToString::to_string),
    })
}

/// Exchange an OAuth 2.1 authorization code + PKCE `code_verifier` for tokens.
#[allow(clippy::too_many_arguments)]
pub fn exchange_authorization_code(
    token_endpoint: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    resource: Option<&str>,
    allow_loopback: bool,
) -> Result<OAuthTokenSet, McpError> {
    request_token_set(
        token_endpoint,
        client_id,
        client_secret,
        vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", code_verifier),
            ("redirect_uri", redirect_uri),
        ],
        None,
        resource,
        allow_loopback,
        "token endpoint",
    )
}

fn generate_random_b64url() -> Result<String, McpError> {
    let mut raw = [0u8; 32];
    getrandom::getrandom(&mut raw).map_err(|e| McpError::OAuth(e.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let ha = Sha256::digest(a);
    let hb = Sha256::digest(b);
    let mut diff = 0u8;
    for (x, y) in ha.iter().zip(hb.iter()) {
        diff |= x ^ y;
    }
    diff == 0 && a.len() == b.len()
}

fn send_http_html(stream: &mut TcpStream, status_line: &str, body: &str) {
    write_http_response(stream, status_line, "text/html; charset=utf-8", body);
}

/// Interactive OAuth 2.1 flow with explicit optional `client_id`, `scopes`, and callback `timeout`.
pub fn run_interactive_oauth_flow_with_options<F>(
    server_id: &str,
    server_url: &str,
    vault: Arc<Vault>,
    client_id: Option<&str>,
    scopes: &[String],
    timeout: Duration,
    on_auth_url: F,
) -> Result<OAuthTokenSet, McpError>
where
    F: FnOnce(&str),
{
    let allow_loopback = is_loopback_url(server_url);
    let metadata = discover_oauth_metadata(server_url)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let (resolved_client_id, client_secret) = match trim_non_empty(client_id) {
        Some(cid) => (cid.to_string(), None),
        None => {
            let reg_ep = metadata.registration_endpoint.as_deref().ok_or_else(|| {
                McpError::OAuth(
                    "OAuth server has no registration_endpoint and no client_id was supplied"
                        .into(),
                )
            })?;
            let reg = register_dynamic_client(reg_ep, &redirect_uri, "Nola", allow_loopback)?;
            (reg.client_id, reg.client_secret)
        }
    };

    let pkce = McpOAuthManager::generate_pkce()?;
    let expected_state = generate_random_b64url()?;

    let mut auth_url = Url::parse(&metadata.authorization_endpoint)
        .map_err(|e| McpError::OAuth(format!("invalid authorization_endpoint: {e}")))?;
    {
        let mut qp = auth_url.query_pairs_mut();
        qp.append_pair("response_type", "code");
        qp.append_pair("client_id", &resolved_client_id);
        qp.append_pair("redirect_uri", &redirect_uri);
        qp.append_pair("code_challenge", &pkce.challenge);
        qp.append_pair("code_challenge_method", &pkce.method);
        qp.append_pair("state", &expected_state);
        let effective_scopes = if !scopes.is_empty() {
            scopes
        } else {
            &metadata.scopes_supported
        };
        if !effective_scopes.is_empty() {
            qp.append_pair("scope", &effective_scopes.join(" "));
        }
        if let Some(res) = metadata.resource.as_deref() {
            qp.append_pair("resource", res);
        }
    }

    let validated_auth_url = validate_browser_launch_url(auth_url.as_str())?;
    on_auth_url(validated_auth_url.as_str());

    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    let code = loop {
        if Instant::now() >= deadline {
            return Err(McpError::OAuth(
                "timed out waiting for OAuth loopback callback".into(),
            ));
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let (buf, _) = match read_http_header_block(&mut stream, MAX_OAUTH_CALLBACK_HEADER_BYTES) {
                    Ok(res) => res,
                    Err(()) => {
                        send_http_html(
                            &mut stream,
                            "431 Request Header Fields Too Large",
                            "Request headers too large",
                        );
                        continue;
                    }
                };
                if buf.is_empty() {
                    continue;
                }
                let req_text = String::from_utf8_lossy(&buf);
                let (method, target) = parse_http_request_line(&req_text);
                if !method.eq_ignore_ascii_case("GET") {
                    send_http_html(&mut stream, "405 Method Not Allowed", "Method Not Allowed");
                    continue;
                }
                let callback_url = match Url::parse(&format!("http://127.0.0.1{target}")) {
                    Ok(u) => u,
                    Err(_) => {
                        send_http_html(&mut stream, "400 Bad Request", "Invalid callback URL");
                        continue;
                    }
                };
                if callback_url.path() != "/callback" {
                    send_http_html(&mut stream, "404 Not Found", "Not Found");
                    continue;
                }
                let params: BTreeMap<String, String> = callback_url
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();

                let returned_state = params.get("state").map(String::as_str).unwrap_or("");
                if !constant_time_eq(returned_state.as_bytes(), expected_state.as_bytes()) {
                    send_http_html(
                        &mut stream,
                        "400 Bad Request",
                        "<html><body><h1>Invalid OAuth state</h1></body></html>",
                    );
                    continue;
                }

                if let Some(oauth_err) = params.get("error") {
                    let desc = params
                        .get("error_description")
                        .map(String::as_str)
                        .unwrap_or("authorization denied");
                    send_http_html(
                        &mut stream,
                        "400 Bad Request",
                        "<html><body><h1>Authorization failed</h1></body></html>",
                    );
                    return Err(McpError::OAuth(format!(
                        "OAuth provider returned error '{oauth_err}': {desc}"
                    )));
                }

                let Some(auth_code) = trim_non_empty(params.get("code").map(String::as_str))
                    .map(ToString::to_string)
                else {
                    send_http_html(
                        &mut stream,
                        "400 Bad Request",
                        "<html><body><h1>Missing authorization code</h1></body></html>",
                    );
                    return Err(McpError::OAuth(
                        "OAuth callback missing authorization code".into(),
                    ));
                };

                send_http_html(
                    &mut stream,
                    "200 OK",
                    "<html><body><h1>Nola MCP authorization complete</h1><p>You may close this tab.</p></body></html>",
                );
                break auth_code;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(McpError::Io(e)),
        }
    };

    let tokens = exchange_authorization_code(
        &metadata.token_endpoint,
        &resolved_client_id,
        client_secret.as_deref(),
        &code,
        &pkce.verifier,
        &redirect_uri,
        metadata.resource.as_deref(),
        allow_loopback,
    )?;
    let oauth_mgr = McpOAuthManager::new(vault);
    oauth_mgr.store_tokens(server_id, &tokens)?;
    Ok(tokens)
}

fn shared_oauth_refresh_locks() -> &'static KeyedLocks {
    static LOCKS: std::sync::OnceLock<KeyedLocks> = std::sync::OnceLock::new();
    LOCKS.get_or_init(KeyedLocks::new)
}

/// Manages PKCE generation, encrypted vault persistence, and single-flight token refresh.
pub struct McpOAuthManager {
    vault: Arc<Vault>,
}

impl McpOAuthManager {
    pub fn new(vault: Arc<Vault>) -> Self {
        Self { vault }
    }

    fn lock_for(&self, server_id: &str) -> Arc<std::sync::Mutex<()>> {
        shared_oauth_refresh_locks().lock_for(server_id)
    }

    pub fn generate_pkce() -> Result<PkceChallenge, McpError> {
        let verifier = generate_random_b64url()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok(PkceChallenge {
            verifier,
            challenge,
            method: "S256".into(),
        })
    }

    fn vault_key(server_id: &str) -> String {
        format!("mcp_oauth:{server_id}")
    }

    fn is_expiring(tokens: &OAuthTokenSet) -> bool {
        tokens
            .expires_at_ms
            .map(|exp| now_ms().saturating_add(60_000) >= exp)
            .unwrap_or(false)
    }

    fn store_tokens_unlocked(&self, server_id: &str, tokens: &OAuthTokenSet) -> Result<(), McpError> {
        let raw = serde_json::to_string(tokens)?;
        self.vault
            .set_secret(&Self::vault_key(server_id), &raw)
            .map_err(|e| McpError::OAuth(e.to_string()))
    }

    pub fn store_tokens(&self, server_id: &str, tokens: &OAuthTokenSet) -> Result<(), McpError> {
        let server_lock = self.lock_for(server_id);
        let _guard = server_lock.lock().unwrap();
        self.store_tokens_unlocked(server_id, tokens)
    }

    pub fn load_tokens(&self, server_id: &str) -> Result<Option<OAuthTokenSet>, McpError> {
        let raw = self
            .vault
            .get_secret(&Self::vault_key(server_id))
            .map_err(|e| McpError::OAuth(e.to_string()))?;
        match raw {
            Some(s) => Ok(Some(serde_json::from_str(&s)?)),
            None => Ok(None),
        }
    }

    /// Return a valid access token with an explicit loopback trust policy from the originating MCP server.
    pub fn valid_access_token_with_policy(
        &self,
        server_id: &str,
        allow_loopback_override: Option<bool>,
    ) -> Result<Option<String>, McpError> {
        let Some(tokens) = self.load_tokens(server_id)? else {
            return Ok(None);
        };
        if !Self::is_expiring(&tokens) {
            return Ok(Some(tokens.access_token));
        }

        // Single-flight per-server lock so concurrent requests never double-spend a refresh token.
        let server_lock = self.lock_for(server_id);
        let _guard = server_lock.lock().unwrap();

        // Re-check after acquiring lock in case another caller just refreshed!
        let Some(latest) = self.load_tokens(server_id)? else {
            return Ok(None);
        };
        if !Self::is_expiring(&latest) {
            return Ok(Some(latest.access_token));
        }

        let Some(refresh_token) = latest.refresh_token.as_deref().filter(|s| !s.is_empty()) else {
            let already_expired = latest
                .expires_at_ms
                .map(|exp| now_ms() >= exp)
                .unwrap_or(false);
            if already_expired {
                return Err(McpError::OAuth(
                    "access token expired and no refresh_token available".into(),
                ));
            }
            return Ok(Some(latest.access_token));
        };
        let allow_loopback = allow_loopback_override.unwrap_or(latest.allow_loopback);
        let refreshed = request_token_set(
            &latest.token_endpoint,
            &latest.client_id,
            latest.client_secret.as_deref(),
            vec![
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ],
            latest.refresh_token.clone(),
            latest.resource.as_deref(),
            allow_loopback,
            "token refresh",
        )?;
        self.store_tokens_unlocked(server_id, &refreshed)?;
        Ok(Some(refreshed.access_token))
    }
}
