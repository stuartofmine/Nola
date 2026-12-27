// SPDX-License-Identifier: AGPL-3.0-only
//! Resolve once and pin every address before sending a model or channel request.
use nola_llm::is_loopback_url;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;
use url::Url;

#[derive(Clone, Copy)]
pub(crate) enum Scope {
    ConfiguredModel,
    ChannelProbe,
}

impl Scope {
    fn allows(self, ip: IpAddr) -> bool {
        let lan = matches!(self, Self::ConfiguredModel);
        match ip.to_canonical() {
            IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                a != 0
                    && !v4.is_link_local()
                    && !v4.is_multicast()
                    && !v4.is_broadcast()
                    && (lan || !(v4.is_private() || (a == 100 && (64..=127).contains(&b))))
            }
            IpAddr::V6(v6) => {
                let prefix = v6.segments()[0];
                !v6.is_unspecified()
                    && !v6.is_multicast()
                    && prefix & 0xffc0 != 0xfe80
                    && (lan || prefix & 0xfe00 != 0xfc00)
            }
        }
    }
}

pub(crate) fn is_local_or_lan_url(raw_url: &str) -> bool {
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

pub(crate) fn resolve(raw_url: &str, scope: Scope) -> Result<(Url, Vec<SocketAddr>), String> {
    let parsed = Url::parse(raw_url).map_err(|e| format!("invalid probe URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("probe URL must use http:// or https://".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err("invalid probe URL".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "probe URL missing host".to_string())?;
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        host_lc.as_str(),
        "metadata.google.internal" | "metadata.goog" | "169.254.169.254"
    ) {
        return Err("probe target rejected: cloud metadata host is blocked".into());
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if host_lc == "localhost" || host_lc.ends_with(".localhost") {
        let mut addrs: Vec<SocketAddr> = ("localhost", port)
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
    let addrs: Vec<_> = (clean_host, port)
        .to_socket_addrs()
        .map_err(|e| {
            format!("probe target rejected: DNS resolution failed for '{clean_host}': {e}")
        })?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "probe target rejected: DNS resolution returned no addresses for '{clean_host}'"
        ));
    }
    for addr in &addrs {
        if !scope.allows(addr.ip()) {
            return Err(format!(
                "probe target rejected: host resolves to blocked IP {}",
                addr.ip()
            ));
        }
    }
    Ok((parsed, addrs))
}

pub(crate) fn http_client(
    raw: &str,
    scope: Scope,
    timeout: Duration,
) -> Result<reqwest::blocking::ClientBuilder, String> {
    let (url, addrs) = resolve(raw, scope)?;
    let mut client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    if is_local_or_lan_url(raw) {
        client = client.no_proxy();
    }
    if let Some(url::Host::Domain(host)) = url.host() {
        client = client.resolve_to_addrs(host, &addrs);
    }
    Ok(client)
}
