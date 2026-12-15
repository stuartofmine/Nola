// SPDX-License-Identifier: Apache-2.0
//! SSRF / same-origin / LAN URL guards and real upstream model connection probing.

use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use nola_llm::is_loopback_url;
use nola_store::Store;
use nola_types::now_ms;
use serde_json::{json, Value};
use url::Url;

use crate::config::load_active_config;
use crate::web_api::infer_model_capabilities;

pub(super) fn same_origin_url(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    let (Some(ha), Some(hb)) = (ua.host_str(), ub.host_str()) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ha.eq_ignore_ascii_case(hb)
        && ua.port_or_known_default() == ub.port_or_known_default()
}

pub(super) fn is_disallowed_probe_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                return false;
            }
            let oct = v4.octets();
            v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || oct[0] == 0
                || (oct[0] == 100 && (oct[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return false;
            }
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_disallowed_probe_ip(IpAddr::V4(mapped_v4));
            }
            let segs = v6.segments();
            v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (segs[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
        }
    }
}

pub(super) fn validate_probe_url_ssrf(raw_url: &str) -> Result<(Url, Vec<SocketAddr>), String> {
    let parsed = Url::parse(raw_url).map_err(|e| format!("invalid probe URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("probe URL must use http:// or https://".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "probe URL missing host".to_string())?;
    let host_lc = host.to_ascii_lowercase();
    if matches!(
        host_lc.as_str(),
        "metadata.google.internal" | "metadata.goog" | "169.254.169.254"
    ) {
        return Err("probe target rejected: cloud metadata host is blocked".into());
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.eq_ignore_ascii_case("localhost") {
        let mut addrs: Vec<SocketAddr> = (clean_host, port)
            .to_socket_addrs()
            .map(|iter| iter.filter(|sock| sock.ip().is_loopback()).collect())
            .unwrap_or_default();
        if addrs.is_empty() {
            addrs = vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
            ];
        }
        return Ok((parsed, addrs));
    }
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_disallowed_probe_ip(ip) {
            return Err(format!(
                "probe target rejected: private or link-local IP {ip} is blocked"
            ));
        }
        return Ok((parsed, vec![SocketAddr::new(ip, port)]));
    }
    let addrs: Vec<SocketAddr> = (clean_host, port)
        .to_socket_addrs()
        .map_err(|e| format!("probe target rejected: DNS resolution failed for '{clean_host}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "probe target rejected: DNS resolution returned no addresses for '{clean_host}'"
        ));
    }
    for sock in &addrs {
        if is_disallowed_probe_ip(sock.ip()) {
            return Err(format!(
                "probe target rejected: host resolves to private or link-local IP {}",
                sock.ip()
            ));
        }
    }
    Ok((parsed, addrs))
}

fn is_disallowed_configured_endpoint_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_private() {
                return false;
            }
            let oct = v4.octets();
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || oct[0] == 0
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return false;
            }
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_disallowed_configured_endpoint_ip(IpAddr::V4(mapped_v4));
            }
            let segs = v6.segments();
            if (segs[0] & 0xfe00) == 0xfc00 {
                return false; // ULA LAN fc00::/7
            }
            v6.is_unspecified() || v6.is_multicast() || (segs[0] & 0xffc0) == 0xfe80
            // Link-local fe80::/10
        }
    }
}

pub(super) fn is_local_or_lan_url(raw_url: &str) -> bool {
    if is_loopback_url(raw_url) {
        return true;
    }
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    match clean.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback() || v4.is_private(),
        Ok(IpAddr::V6(v6)) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => false,
    }
}

/// Validates a user-configured saved model endpoint URL: still blocks cloud metadata
/// (`169.254.169.254`, `metadata.google.internal`), link-local, unspecified, multicast,
/// and broadcast addresses, while allowing owner-configured LAN endpoints (RFC1918 / ULA).
pub(super) fn validate_configured_endpoint_url(
    raw_url: &str,
) -> Result<(Url, Vec<SocketAddr>), String> {
    let parsed = Url::parse(raw_url).map_err(|e| format!("invalid probe URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("probe URL must use http:// or https://".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "probe URL missing host".to_string())?;
    let host_lc = host.to_ascii_lowercase();
    if matches!(
        host_lc.as_str(),
        "metadata.google.internal" | "metadata.goog" | "169.254.169.254"
    ) {
        return Err("probe target rejected: cloud metadata host is blocked".into());
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.eq_ignore_ascii_case("localhost") {
        let mut addrs: Vec<SocketAddr> = (clean_host, port)
            .to_socket_addrs()
            .map(|iter| iter.filter(|sock| sock.ip().is_loopback()).collect())
            .unwrap_or_default();
        if addrs.is_empty() {
            addrs = vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
            ];
        }
        return Ok((parsed, addrs));
    }
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_disallowed_configured_endpoint_ip(ip) {
            return Err(format!(
                "probe target rejected: link-local or invalid IP {ip} is blocked"
            ));
        }
        return Ok((parsed, vec![SocketAddr::new(ip, port)]));
    }
    let addrs: Vec<SocketAddr> = (clean_host, port)
        .to_socket_addrs()
        .map_err(|e| format!("probe target rejected: DNS resolution failed for '{clean_host}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "probe target rejected: DNS resolution returned no addresses for '{clean_host}'"
        ));
    }
    for sock in &addrs {
        if is_disallowed_configured_endpoint_ip(sock.ip()) {
            return Err(format!(
                "probe target rejected: host resolves to link-local or invalid IP {}",
                sock.ip()
            ));
        }
    }
    Ok((parsed, addrs))
}

pub(super) fn run_real_model_connection_probe(store: &Store, body: &Value) -> Value {
    let start = Instant::now();
    let cfg = load_active_config(store);
    let conn_id = body
        .get("connection_id")
        .or_else(|| body.get("connectionId"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let model_id = body
        .get("model_id")
        .or_else(|| body.get("modelId"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let profile_id = body.get("profile_id").cloned().unwrap_or(Value::Null);

    let conn = cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == conn_id)
        .or_else(|| {
            profile_id
                .as_str()
                .and_then(|pid| pid.split_once(':'))
                .and_then(|(cid, _)| cfg.llm.connections.iter().find(|c| c.id == cid))
        });

    let caller_endpoint = body
        .get("endpoint")
        .or_else(|| body.get("base_url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let base_url = caller_endpoint
        .clone()
        .or_else(|| conn.map(|c| c.endpoint.clone()))
        .unwrap_or_default();

    let caps = infer_model_capabilities(
        model_id,
        conn.and_then(|c| c.models.iter().find(|m| m.id == model_id))
            .and_then(|m| m.capabilities.as_ref()),
    );

    if base_url.is_empty() {
        return json!({
            "ok": false,
            "reachable": false,
            "httpStatus": Value::Null,
            "latencyMs": start.elapsed().as_millis() as u64,
            "error": "missing endpoint/connection_id for probe",
            "profile_id": profile_id,
            "capabilities": {
                "toolCalls": caps.tool_calls,
                "imageInput": caps.image_input,
                "reasoning": caps.reasoning,
                "samplingParameters": caps.sampling_parameters
            }
        });
    }

    let effective_proto = conn
        .and_then(|c| c.protocol.as_deref())
        .or_else(|| body.get("protocol").and_then(|v| v.as_str()))
        .unwrap_or("openai_chat")
        .to_ascii_lowercase();
    let trimmed = base_url.trim_end_matches('/');
    let probe_url = if trimmed.ends_with("/models") {
        trimmed.to_string()
    } else if matches!(effective_proto.as_str(), "gemini" | "google_gemini") {
        if trimmed.ends_with("/v1beta") || trimmed.ends_with("/v1") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1beta/models")
        }
    } else if matches!(effective_proto.as_str(), "anthropic" | "anthropic_messages") {
        if trimmed.ends_with("/v1") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1/models")
        }
    } else {
        format!("{trimmed}/models")
    };
    // SEC-3: Allow RFC1918 LAN endpoints when probing a saved owner-configured connection;
    // strictly block private/link-local/metadata IPs for arbitrary caller-supplied URLs.
    let matches_saved_connection = conn.is_some_and(|c| {
        caller_endpoint
            .as_deref()
            .is_none_or(|ep| same_origin_url(ep, &c.endpoint))
    });
    let ssrf_check = if matches_saved_connection {
        validate_configured_endpoint_url(&probe_url)
    } else {
        validate_probe_url_ssrf(&probe_url)
    };
    let (validated_url, pinned_addrs) = match ssrf_check {
        Ok(pair) => pair,
        Err(ssrf_err) => {
            return json!({
                "ok": false,
                "reachable": false,
                "httpStatus": Value::Null,
                "latencyMs": start.elapsed().as_millis() as u64,
                "error": ssrf_err,
                "profile_id": profile_id,
                "capabilities": {
                    "toolCalls": caps.tool_calls,
                    "imageInput": caps.image_input,
                    "reasoning": caps.reasoning,
                    "samplingParameters": caps.sampling_parameters
                }
            });
        }
    };

    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(&probe_url) {
        builder = builder.no_proxy();
    }
    if let Some(host) = validated_url.host_str() {
        let clean_host = host.trim_start_matches('[').trim_end_matches(']');
        if !pinned_addrs.is_empty() && clean_host.parse::<IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(host, &pinned_addrs);
        }
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => {
            return json!({
                "ok": false,
                "reachable": false,
                "httpStatus": Value::Null,
                "latencyMs": start.elapsed().as_millis() as u64,
                "error": e.to_string(),
                "profile_id": profile_id
            });
        }
    };

    let mut req_builder = client.get(&probe_url);
    // SEC-3: NEVER attach a saved connection's Vault/env API key when caller-supplied
    // `endpoint` has a different scheme/host/port than `conn.endpoint`!
    let allow_saved_credential = match (conn, caller_endpoint.as_deref()) {
        (Some(_), None) => true,
        (Some(c), Some(supplied)) => same_origin_url(supplied, &c.endpoint),
        (None, _) => false,
    };
    if let (Some(c), true) = (conn, allow_saved_credential) {
        let key = c
            .api_key_env
            .as_deref()
            .and_then(|k| std::env::var(k).ok())
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                c.api_key.as_deref().and_then(|raw| {
                    if let Some(env_name) = raw.strip_prefix("env:") {
                        std::env::var(env_name.trim()).ok()
                    } else if !raw.trim().is_empty() {
                        Some(raw.trim().to_string())
                    } else {
                        None
                    }
                })
            });
        if let Some(k) = key {
            if matches!(effective_proto.as_str(), "anthropic" | "anthropic_messages") {
                req_builder = req_builder
                    .header("x-api-key", k)
                    .header("anthropic-version", "2023-06-01");
            } else if matches!(effective_proto.as_str(), "gemini" | "google_gemini") {
                req_builder = req_builder.header("x-goog-api-key", k);
            } else {
                req_builder = req_builder.bearer_auth(k);
            }
        }
    }

    match req_builder.send() {
        Ok(mut resp) => {
            let status_code = resp.status().as_u16();
            let http_ok = resp.status().is_success();
            let mut body_bytes = Vec::new();
            let _ = resp
                .by_ref()
                .take(2 * 1024 * 1024)
                .read_to_end(&mut body_bytes);
            let mut ok = http_ok;
            let mut probe_error: Value = if http_ok {
                Value::Null
            } else {
                json!(format!("upstream returned HTTP {status_code}"))
            };
            if http_ok && !model_id.is_empty() {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&body_bytes) {
                    let mut listed_models: Vec<String> = Vec::new();
                    let mut has_model_list = false;
                    if let Some(arr) = parsed.get("data").and_then(Value::as_array) {
                        has_model_list = true;
                        for item in arr {
                            if let Some(id) = item
                                .get("id")
                                .or_else(|| item.get("name"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                listed_models
                                    .push(id.strip_prefix("models/").unwrap_or(id).to_string());
                            }
                        }
                    }
                    if let Some(arr) = parsed.get("models").and_then(Value::as_array) {
                        has_model_list = true;
                        for item in arr {
                            if let Some(id) = item
                                .get("name")
                                .or_else(|| item.get("id"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                listed_models
                                    .push(id.strip_prefix("models/").unwrap_or(id).to_string());
                            }
                        }
                    }
                    if has_model_list {
                        let target_clean = model_id.strip_prefix("models/").unwrap_or(model_id);
                        if !listed_models
                            .iter()
                            .any(|m| m == target_clean || m == model_id)
                        {
                            ok = false;
                            probe_error = json!("model_not_found");
                        }
                    }
                }
            }
            if ok && !conn_id.is_empty() && !model_id.is_empty() {
                let proto = body
                    .get("protocol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("chat_completions");
                let cred_binding = body
                    .get("credential_binding")
                    .cloned()
                    .unwrap_or_else(|| json!("vault"));
                let account_rev = body.get("account_revision").cloned().unwrap_or(Value::Null);
                let _ = store.set_kv(
                    &format!("model_cap_probe:{conn_id}:{model_id}"),
                    &json!({
                        "model_id": model_id,
                        "protocol": proto,
                        "evidence": {
                            "text_generation": true,
                            "credential_binding": cred_binding,
                            "account_revision": account_rev,
                            "observed_at_ms": now_ms(),
                            "requests_sent": 1
                        }
                    }),
                );
            }
            json!({
                "ok": ok,
                "reachable": true,
                "httpStatus": status_code,
                "latencyMs": start.elapsed().as_millis() as u64,
                "error": probe_error,
                "profile_id": profile_id,
                "capabilities": {
                    "toolCalls": caps.tool_calls,
                    "imageInput": caps.image_input,
                    "reasoning": caps.reasoning,
                    "samplingParameters": caps.sampling_parameters
                }
            })
        }
        Err(e) => json!({
            "ok": false,
            "reachable": false,
            "httpStatus": Value::Null,
            "latencyMs": start.elapsed().as_millis() as u64,
            "error": e.to_string(),
            "profile_id": profile_id,
            "capabilities": {
                "toolCalls": caps.tool_calls,
                "imageInput": caps.image_input,
                "reasoning": caps.reasoning,
                "samplingParameters": caps.sampling_parameters
            }
        }),
    }
}

