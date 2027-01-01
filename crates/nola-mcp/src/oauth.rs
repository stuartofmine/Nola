// SPDX-License-Identifier: AGPL-3.0-only
//! MCP OAuth 2.1 PKCE, RFC 9728/8414 metadata discovery, RFC 7591 dynamic client
//! registration, interactive loopback authorization-code flow, and single-flight
//! token refresh wired directly to `nola-store::Vault`.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use nola_store::Vault;
use nola_types::{now_ms, McpServerConfig};
use reqwest::blocking::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::common::{is_loopback_url, non_empty_str, read_bounded_json, read_error_snippet, trim_non_empty, KeyedLocks};
use crate::loopback::{Loopback, Visit};
use crate::McpError;

/// Default maximum time to wait for the user's browser to hit the loopback OAuth callback.
/// The person may have to create an account there first.
pub const DEFAULT_OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_OAUTH_RESPONSE_BYTES: u64 = 256 * 1024;
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const TOKEN_REFRESH: &str = "token refresh";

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

/// Where and how to sign in to one server.
struct OAuthMetadata {
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    scopes_supported: Vec<String>,
    resource: Option<String>,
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
fn validate_browser_launch_url(raw_url: &str) -> Result<Url, McpError> {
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
        let message = format!("{op} returned HTTP {status}: {snippet}");
        // A refused renewal is final. Any other failure may pass.
        return Err(if op == TOKEN_REFRESH && matches!(status.as_u16(), 400 | 401) { McpError::SignInNeeded(message) } else { McpError::OAuth(message) });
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

/// The value of one parameter of a `WWW-Authenticate: Bearer` header.
fn challenge_value(header: &str, name: &str) -> Option<String> {
    let at = header.match_indices(name).map(|(at, _)| at).find(|at| {
        let before = header[..*at].chars().next_back();
        before.is_none_or(|c| c == ' ' || c == ',') && header[at + name.len()..].trim_start().starts_with('=')
    })?;
    let rest = header[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
    let value = rest.strip_prefix('"').map_or_else(|| rest.split([',', ' ']).next(), |quoted| quoted.split('"').next());
    trim_non_empty(value).map(ToString::to_string)
}

/// What a refused request says about the sign-in: the address of the metadata and the scope.
fn read_challenge(server_url: &str, allow_loopback: bool) -> (Option<String>, Option<String>) {
    let Ok((client, url)) = build_pinned_oauth_client(server_url, allow_loopback) else { return (None, None) };
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let Ok(resp) = client.post(url).header("accept", "application/json, text/event-stream").json(&hello).send() else { return (None, None) };
    let header = resp.headers().get_all("www-authenticate").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", ");
    (challenge_value(&header, "resource_metadata"), challenge_value(&header, "scope"))
}

/// Finds where and how to sign in to an MCP server: RFC 9728 for the server, then
/// RFC 8414 or OpenID Connect for its sign-in service. Every address is checked first.
fn discover(server_url: &str) -> Result<(OAuthMetadata, Option<String>), McpError> {
    let allow_loopback = is_loopback_url(server_url);
    let (parsed_server, _, _) = validate_oauth_url(server_url, allow_loopback)?;

    let (hint, challenge_scope) = read_challenge(server_url, allow_loopback);
    let mut prm_candidates = well_known_candidates(&parsed_server, "oauth-protected-resource")?;
    if let Some(hint) = hint.filter(|hint| validate_oauth_url(hint, allow_loopback).is_ok()) { prm_candidates.insert(0, hint); }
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
    let mut as_candidates = well_known_candidates(&auth_server_url, "oauth-authorization-server")?;
    as_candidates.extend(well_known_candidates(&auth_server_url, "openid-configuration")?);
    let own_path = auth_server_url.path().trim_end_matches('/');
    if !own_path.is_empty() { as_candidates.push(format!("{}{own_path}/.well-known/openid-configuration", origin_of(&auth_server_url)?)); }
    let as_meta = fetch_well_known_json(&as_candidates, allow_loopback, false)?
        .ok_or_else(|| McpError::OAuth(format!("'{auth_server_url}' does not say how to sign in")))?;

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
    if let Some(iss) = non_empty_str(&as_meta, "issuer").filter(|iss| iss.trim_end_matches('/') != expected_issuer) {
        return Err(McpError::OAuth(format!("issuer '{iss}' does not match authorization server '{expected_issuer}'")));
    }
    // The list of the sign-in service covers everything it guards. Only a server without its own list falls back to it.
    let scopes_supported = if prm.is_some() { prm_scopes } else { string_list(&as_meta, "scopes_supported") };
    let code_challenge_methods_supported = string_list(&as_meta, "code_challenge_methods_supported");
    if !code_challenge_methods_supported.is_empty()
        && !code_challenge_methods_supported.iter().any(|m| m == "S256")
    {
        return Err(McpError::OAuth(
            "authorization server metadata does not advertise required PKCE S256 support".into(),
        ));
    }

    Ok((OAuthMetadata {
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        scopes_supported,
        resource: prm_resource,
    }, challenge_scope))
}

/// RFC 7591: introduces this computer to the sign-in service. Returns the client id and its secret, if it has one.
fn register_dynamic_client(endpoint: &str, redirect_uri: &str, allow_loopback: bool) -> Result<(String, Option<String>), McpError> {
    let (client, parsed) = build_pinned_oauth_client(endpoint, allow_loopback)?;
    let answer = send_oauth_json_request(client.post(parsed).json(&json!({
        "client_name": "Nola",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    })), "dynamic client registration")?;
    let id = non_empty_str(&answer, "client_id").ok_or_else(|| McpError::OAuth("DCR response missing non-empty client_id".into()))?;
    Ok((id, non_empty_str(&answer, "client_secret")))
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
fn exchange_authorization_code(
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

/// One sign-in to one server, in a browser on this computer.
pub struct SignIn<'a> {
    pub server: &'a McpServerConfig,
    pub vault: Arc<Vault>,
    /// Set by whoever no longer waits for the browser.
    pub stop: &'a AtomicBool,
    /// The whole HTTP answer that the browser shows at the end.
    pub page: &'a dyn Fn(bool) -> String,
}

/// Runs until the person agreed, refused or stopped. `open` gets the address for the browser.
pub fn sign_in(request: SignIn, open: impl FnOnce(&str)) -> Result<(), McpError> {
    let SignIn { server, vault, stop, page } = request;
    let server_url = trim_non_empty(server.url.as_deref()).ok_or_else(|| McpError::OAuth("this server has no web address".into()))?;
    let allow_loopback = is_loopback_url(server_url);
    let (metadata, challenge_scope) = discover(server_url)?;
    let browser = Loopback::open(&[0])?;
    let redirect_uri = format!("http://127.0.0.1:{}/callback", browser.port());

    let (client_id, client_secret) = match trim_non_empty(server.oauth_client_id.as_deref()) {
        Some(cid) => (cid.to_string(), None),
        None => {
            let reg_ep = metadata.registration_endpoint.as_deref().ok_or_else(|| {
                McpError::OAuth("OAuth server has no registration_endpoint and no client_id was supplied".into())
            })?;
            register_dynamic_client(reg_ep, &redirect_uri, allow_loopback)?
        }
    };

    let pkce = McpOAuthManager::generate_pkce()?;
    let expected_state = generate_random_b64url()?;
    let scope = if server.oauth_scopes.is_empty() { challenge_scope.unwrap_or_else(|| metadata.scopes_supported.join(" ")) } else { server.oauth_scopes.join(" ") };
    let mut auth_url = Url::parse(&metadata.authorization_endpoint)
        .map_err(|e| McpError::OAuth(format!("invalid authorization_endpoint: {e}")))?;
    {
        let mut qp = auth_url.query_pairs_mut();
        qp.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", &pkce.method)
            .append_pair("state", &expected_state);
        if !scope.is_empty() { qp.append_pair("scope", &scope); }
        if let Some(res) = metadata.resource.as_deref() { qp.append_pair("resource", res); }
    }
    open(validate_browser_launch_url(auth_url.as_str())?.as_str());

    // The page tells the truth: it waits until the code was exchanged and the tokens were saved.
    browser.wait(DEFAULT_OAUTH_CALLBACK_TIMEOUT, stop, |address| {
        if address.path() != "/callback" { return Visit::Other(404); }
        let value = |key: &str| address.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned());
        if !constant_time_eq(value("state").unwrap_or_default().as_bytes(), expected_state.as_bytes()) { return Visit::Other(400); }
        let done = match (value("error"), value("code").filter(|code| !code.trim().is_empty())) {
            (Some(error), _) => Err(McpError::OAuth(format!("{error}: {}", value("error_description").as_deref().unwrap_or("authorization denied")))),
            (None, None) => Err(McpError::OAuth("OAuth callback missing authorization code".into())),
            (None, Some(code)) => exchange_authorization_code(
                &metadata.token_endpoint, &client_id, client_secret.as_deref(), &code, &pkce.verifier,
                &redirect_uri, metadata.resource.as_deref(), allow_loopback,
            ).and_then(|tokens| McpOAuthManager::new(Arc::clone(&vault)).store_tokens(&server.id, &tokens)),
        };
        let answer = page(done.is_ok());
        Visit::Done(done, answer)
    }).unwrap_or_else(|| Err(if stop.load(Ordering::SeqCst) { McpError::Cancelled("sign-in stopped".into()) }
        else { McpError::OAuth("timed out waiting for the browser".into()) }))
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

    fn store_tokens(&self, server_id: &str, tokens: &OAuthTokenSet) -> Result<(), McpError> {
        let server_lock = self.lock_for(server_id);
        let _guard = server_lock.lock().unwrap();
        self.store_tokens_unlocked(server_id, tokens)
    }

    fn load_tokens(&self, server_id: &str) -> Result<Option<OAuthTokenSet>, McpError> {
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

        if latest.refresh_token.as_deref().is_none_or(str::is_empty) {
            if latest.expires_at_ms.is_some_and(|exp| now_ms() >= exp) {
                return Err(McpError::SignInNeeded("the sign-in has expired".into()));
            }
            return Ok(Some(latest.access_token));
        }
        self.refresh_unlocked(server_id, latest, allow_loopback_override).map(Some)
    }

    /// The server refused `refused` although it looked valid: it was revoked, or its lifetime was never told.
    /// `true` when another token is ready, also one that a parallel request just fetched.
    pub(crate) fn renew_refused(&self, server_id: &str, refused: &str, allow_loopback: bool) -> Result<bool, McpError> {
        let server_lock = self.lock_for(server_id);
        let _guard = server_lock.lock().unwrap();
        let Some(latest) = self.load_tokens(server_id)? else { return Ok(false) };
        if latest.access_token != refused { return Ok(true); }
        if latest.refresh_token.as_deref().is_none_or(str::is_empty) { return Ok(false); }
        self.refresh_unlocked(server_id, latest, Some(allow_loopback)).map(|_| true)
    }

    fn refresh_unlocked(&self, server_id: &str, latest: OAuthTokenSet, allow_loopback: Option<bool>) -> Result<String, McpError> {
        let refreshed = match request_token_set(
            &latest.token_endpoint,
            &latest.client_id,
            latest.client_secret.as_deref(),
            vec![("grant_type", "refresh_token"), ("refresh_token", latest.refresh_token.as_deref().unwrap_or_default())],
            latest.refresh_token.clone(),
            latest.resource.as_deref(),
            allow_loopback.unwrap_or(latest.allow_loopback),
            TOKEN_REFRESH,
        ) {
            Ok(tokens) => tokens,
            // Another program of this computer used the same renewal a moment ago and saved the result.
            Err(error) => return match self.load_tokens(server_id)? {
                Some(other) if other.access_token != latest.access_token => Ok(other.access_token),
                _ => Err(error),
            },
        };
        self.store_tokens_unlocked(server_id, &refreshed)?;
        Ok(refreshed.access_token)
    }

    pub fn signed_in(&self, server_id: &str) -> bool { self.load_tokens(server_id).is_ok_and(|tokens| tokens.is_some()) }

    /// Forgets the sign-in. `false` when there was none.
    pub fn sign_out(&self, server_id: &str) -> Result<bool, McpError> {
        let server_lock = self.lock_for(server_id);
        let _guard = server_lock.lock().unwrap();
        let known = self.signed_in(server_id);
        self.vault.delete_secret(&Self::vault_key(server_id)).map_err(|e| McpError::OAuth(e.to_string()))?;
        Ok(known)
    }
}
