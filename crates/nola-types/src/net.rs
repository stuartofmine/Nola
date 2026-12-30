// SPDX-License-Identifier: AGPL-3.0-only
//! Which network addresses a request on behalf of a model may go to.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

/// An address of this computer, of the local network, or of no use at all. Nothing that a model or a
/// server names may lead there.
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

/// Local proxies such as Clash answer every name with an address of this range and forward the
/// connection themselves.
pub fn is_fake_ip_benchmark(ip: IpAddr) -> bool {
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

/// A name that the public DNS knows, unlike `nas.local`.
pub fn is_public_domain_name(dom: &str) -> bool {
    let lower = dom.trim().trim_end_matches('.').to_ascii_lowercase();
    if !lower.contains('.') || lower.parse::<IpAddr>().is_ok() {
        return false;
    }
    !matches!(
        lower.rsplit('.').next().unwrap_or(""),
        "local" | "localhost" | "internal" | "lan" | "home" | "arpa" | "intranet" | "localdomain"
    )
}

/// The addresses of a host, if all of them are public. A client that keeps to them cannot be led
/// elsewhere by a second answer of the DNS.
pub fn public_addresses(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let host = host.trim_matches(['[', ']']);
    let literal = host.parse::<IpAddr>().ok();
    let addresses: Vec<SocketAddr> = match literal {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => (host, port).to_socket_addrs().map_err(|e| format!("dns resolution failed for {host}: {e}"))?.collect(),
    };
    if addresses.is_empty() { return Err(format!("dns returned no addresses for {host}")); }
    let behind_proxy = |ip| literal.is_none() && is_public_domain_name(host) && is_fake_ip_benchmark(ip);
    match addresses.iter().map(SocketAddr::ip).find(|ip| is_forbidden_ip(*ip) && !behind_proxy(*ip)) {
        Some(ip) => Err(format!("blocked SSRF target: {host} resolved to non-public address {ip}")),
        None => Ok(addresses),
    }
}
