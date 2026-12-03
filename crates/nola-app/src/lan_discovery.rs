// SPDX-License-Identifier: Apache-2.0
//! Pure-Rust, zero-new-dependency LAN Host Discovery for Nola v2:
//! - Safe LAN IPv4 selection (OS routing-table UDP probe + Unix `getifaddrs` + strict RFC1918 ranking)
//! - mDNS / DNS-SD `_nola._tcp.local.` responder (RFC 6762 / RFC 6763)
//! - UDP JSON discovery protocol (`NOLA_DISCOVER_V1` on port 45353)
//!
//! Security invariant: discovery packets and replies NEVER include `access_token` or any secret.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const MDNS_MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;
pub const MDNS_SERVICE_TYPE: &str = "_nola._tcp.local.";

pub const UDP_DISCOVERY_PORT: u16 = 45353;
pub const UDP_DISCOVERY_PROBE: &[u8] = b"NOLA_DISCOVER_V1";

const DNS_TYPE_A: u16 = 1;
const DNS_TYPE_PTR: u16 = 12;
const DNS_TYPE_TXT: u16 = 16;
const DNS_TYPE_SRV: u16 = 33;
const DNS_CLASS_IN: u16 = 1;
const DNS_CLASS_IN_CACHE_FLUSH: u16 = 0x8001;
const MDNS_TTL_SECS: u32 = 120;

/// Public LAN host metadata returned by UDP discovery and `GET /api/lan/hosts`.
///
/// Security invariant: NEVER add `access_token` or any credential/secret fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredLanHost {
    pub host_id: String,
    pub name: String,
    pub origin: String,
    pub host: String,
    pub port: u16,
    pub version: String,
    pub tailcat: bool,
}

/// Announcement descriptor advertised by a LAN-bound Nola host via mDNS and UDP discovery.
///
/// Security invariant: NEVER store or transmit `access_token` or any secret here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanHostAnnouncement {
    pub host_id: String,
    pub name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub version: String,
    pub tailcat: bool,
}

impl LanHostAnnouncement {
    pub fn origin(&self) -> String {
        format!("http://{}:{}", self.ip, self.port)
    }

    pub fn to_discovered_host(&self) -> DiscoveredLanHost {
        DiscoveredLanHost {
            host_id: self.host_id.clone(),
            name: self.name.clone(),
            origin: self.origin(),
            host: self.ip.to_string(),
            port: self.port,
            version: self.version.clone(),
            tailcat: self.tailcat,
        }
    }
}

/// Rank candidate IPv4 addresses for LAN reachability:
/// - Rejects `0.0.0.0`, loopback (`127.0.0.0/8`), multicast, and broadcast.
/// - Strictly prioritizes RFC1918 (`192.168.0.0/16`, `10.0.0.0/8`, `172.16.0.0/12`)
///   ahead of other routable unicast addresses.
/// - Strictly excludes link-local (`169.254.0.0/16`) whenever any RFC1918 address exists,
///   and places link-local last otherwise.
pub fn rank_lan_ipv4_candidates(addrs: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let mut seen = HashSet::new();
    let mut rfc1918 = Vec::new();
    let mut other_routable = Vec::new();
    let mut link_local = Vec::new();

    for &addr in addrs {
        if addr.is_unspecified()
            || addr.is_loopback()
            || addr.is_multicast()
            || addr.is_broadcast()
        {
            continue;
        }
        if !seen.insert(addr) {
            continue;
        }
        if addr.is_private() {
            rfc1918.push(addr);
        } else if addr.is_link_local() {
            link_local.push(addr);
        } else {
            other_routable.push(addr);
        }
    }

    let mut ranked = Vec::with_capacity(rfc1918.len() + other_routable.len() + link_local.len());
    let has_rfc1918 = !rfc1918.is_empty();
    ranked.extend(rfc1918);
    ranked.extend(other_routable);
    if !has_rfc1918 {
        ranked.extend(link_local);
    }
    ranked
}

/// Probe the OS routing table's primary outbound IPv4 without sending any packets.
fn probe_primary_outbound_ipv4() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    for target in ["192.0.2.1:80", "8.8.8.8:80"] {
        if let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
            let _ = sock.set_nonblocking(true);
            if sock.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                    out.push(*v4.ip());
                }
            }
        }
    }
    out
}

#[cfg(unix)]
fn collect_unix_interface_ipv4s() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` populates `ifap` on success (return 0) and is paired with `freeifaddrs`.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return out;
    }
    let mut cursor = ifap;
    while !cursor.is_null() {
        // SAFETY: `cursor` is a valid node in the linked list allocated by `getifaddrs`.
        let ifa = unsafe { &*cursor };
        let flags = ifa.ifa_flags as i32;
        let is_up = (flags & libc::IFF_UP) != 0;
        let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
        if is_up && !is_loopback && !ifa.ifa_addr.is_null() {
            // SAFETY: `ifa_addr` is non-null; check `sa_family` before casting to `sockaddr_in`.
            let family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
            if family == libc::AF_INET {
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                out.push(ip);
            }
        }
        cursor = ifa.ifa_next;
    }
    // SAFETY: `ifap` was returned by `getifaddrs`.
    unsafe { libc::freeifaddrs(ifap) };
    out
}

#[cfg(not(unix))]
fn collect_unix_interface_ipv4s() -> Vec<Ipv4Addr> {
    Vec::new()
}

/// Select the best reachable LAN IPv4 address on this machine.
pub fn select_best_lan_ipv4() -> Option<Ipv4Addr> {
    let mut candidates = probe_primary_outbound_ipv4();
    candidates.extend(collect_unix_interface_ipv4s());
    rank_lan_ipv4_candidates(&candidates).into_iter().next()
}

/// Return a human-friendly local host display name for LAN discovery announcements.
pub fn local_host_display_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is valid writable memory of length `buf.len()`.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) } == 0 {
            let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(raw) = std::str::from_utf8(&buf[..nul_pos]) {
                let trimmed = raw.trim().trim_end_matches(".local");
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim().trim_end_matches(".local");
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "Nola Host".to_string()
}

fn sanitize_dns_label(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|&c| !c.is_control() && c != '.')
        .collect();
    let source = if cleaned.is_empty() {
        fallback
    } else {
        cleaned.as_str()
    };
    truncate_utf8_bytes(source, 63)
}

fn sanitize_mdns_hostname(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let source = if trimmed.is_empty() { fallback } else { trimmed };
    truncate_utf8_bytes(source, 63)
        .trim_end_matches('-')
        .to_string()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn encode_dns_name(buf: &mut Vec<u8>, name: &str) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let truncated = truncate_utf8_bytes(label, 63);
        let bytes = truncated.as_bytes();
        buf.push(bytes.len() as u8);
        buf.extend_from_slice(bytes);
    }
    buf.push(0);
}

fn decode_dns_name(packet: &[u8], start_offset: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut offset = start_offset;
    let mut jumped = false;
    let mut next_offset = start_offset;
    let mut jumps = 0u8;

    loop {
        if offset >= packet.len() {
            return None;
        }
        let len = packet[offset];
        if len == 0 {
            if !jumped {
                next_offset = offset + 1;
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= packet.len() {
                return None;
            }
            jumps += 1;
            if jumps > 16 {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (packet[offset + 1] as usize);
            if ptr >= packet.len() {
                return None;
            }
            if !jumped {
                next_offset = offset + 2;
                jumped = true;
            }
            offset = ptr;
            continue;
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        let label_len = len as usize;
        offset += 1;
        if offset + label_len > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[offset..offset + label_len]).ok()?;
        labels.push(label.to_string());
        offset += label_len;
        if !jumped {
            next_offset = offset;
        }
    }

    Some((labels.join("."), next_offset))
}

fn push_dns_rr(
    packet: &mut Vec<u8>,
    name: &str,
    rr_type: u16,
    rr_class: u16,
    ttl: u32,
    rdata: &[u8],
) {
    encode_dns_name(packet, name);
    packet.extend_from_slice(&rr_type.to_be_bytes());
    packet.extend_from_slice(&rr_class.to_be_bytes());
    packet.extend_from_slice(&ttl.to_be_bytes());
    packet.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    packet.extend_from_slice(rdata);
}

/// Build an RFC 6762 / RFC 6763 mDNS DNS-SD response packet advertising `_nola._tcp.local.`
/// with PTR, SRV, TXT, and A records. Never includes `access_token` or any secret.
pub fn build_mdns_announcement_packet(info: &LanHostAnnouncement) -> Vec<u8> {
    let instance_label = sanitize_dns_label(&info.name, &info.host_id);
    let instance_fqdn = format!("{instance_label}.{MDNS_SERVICE_TYPE}");
    let host_label = sanitize_mdns_hostname(&info.name, "nola-host");
    let host_fqdn = format!("{host_label}.local.");

    let mut packet = Vec::with_capacity(256);
    // DNS Header: ID=0, Flags=0x8400 (QR=1, AA=1), QD=0, AN=4, NS=0, AR=0
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0x8400u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&4u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());

    // 1. PTR: _nola._tcp.local. -> <instance>._nola._tcp.local.
    let mut ptr_rdata = Vec::new();
    encode_dns_name(&mut ptr_rdata, &instance_fqdn);
    push_dns_rr(
        &mut packet,
        MDNS_SERVICE_TYPE,
        DNS_TYPE_PTR,
        DNS_CLASS_IN,
        MDNS_TTL_SECS,
        &ptr_rdata,
    );

    // 2. SRV: <instance>._nola._tcp.local. -> priority=0, weight=0, port, <hostname>.local.
    let mut srv_rdata = Vec::new();
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&info.port.to_be_bytes());
    encode_dns_name(&mut srv_rdata, &host_fqdn);
    push_dns_rr(
        &mut packet,
        &instance_fqdn,
        DNS_TYPE_SRV,
        DNS_CLASS_IN_CACHE_FLUSH,
        MDNS_TTL_SECS,
        &srv_rdata,
    );

    // 3. TXT: ["v=1", "host_id=<id>", "name=<name>", "port=<port>", "tailcat=0|1"]
    let txt_entries = [
        "v=1".to_string(),
        format!("host_id={}", info.host_id),
        format!("name={}", info.name),
        format!("port={}", info.port),
        format!("tailcat={}", if info.tailcat { "1" } else { "0" }),
    ];
    let mut txt_rdata = Vec::new();
    for entry in &txt_entries {
        let clamped = truncate_utf8_bytes(entry, 255);
        let bytes = clamped.as_bytes();
        txt_rdata.push(bytes.len() as u8);
        txt_rdata.extend_from_slice(bytes);
    }
    push_dns_rr(
        &mut packet,
        &instance_fqdn,
        DNS_TYPE_TXT,
        DNS_CLASS_IN_CACHE_FLUSH,
        MDNS_TTL_SECS,
        &txt_rdata,
    );

    // 4. A: <hostname>.local. -> IPv4
    push_dns_rr(
        &mut packet,
        &host_fqdn,
        DNS_TYPE_A,
        DNS_CLASS_IN_CACHE_FLUSH,
        MDNS_TTL_SECS,
        &info.ip.octets(),
    );

    packet
}

/// Build a standard mDNS PTR query packet for `_nola._tcp.local.`.
pub fn build_mdns_nola_query_packet() -> Vec<u8> {
    let mut packet = Vec::with_capacity(48);
    // Header: ID=0, Flags=0 (query), QD=1, AN=0, NS=0, AR=0
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    encode_dns_name(&mut packet, MDNS_SERVICE_TYPE);
    packet.extend_from_slice(&DNS_TYPE_PTR.to_be_bytes());
    packet.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    packet
}

/// Return `true` if `packet` is an mDNS query asking for `_nola._tcp.local.`
/// (or DNS-SD service enumeration `_services._dns-sd._udp.local.`).
pub fn mdns_query_matches_nola(packet: &[u8]) -> bool {
    if packet.len() < 12 {
        return false;
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    // QR bit (0x8000) must be 0 for a query.
    if (flags & 0x8000) != 0 {
        return false;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]);
    let mut offset = 12usize;
    for _ in 0..qdcount {
        let Some((name, next)) = decode_dns_name(packet, offset) else {
            return false;
        };
        if next + 4 > packet.len() {
            return false;
        }
        offset = next + 4;
        let normalized = name.trim_end_matches('.').to_ascii_lowercase();
        if normalized == "_nola._tcp.local"
            || normalized == "_services._dns-sd._udp.local"
            || normalized.ends_with("._nola._tcp.local")
        {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn bind_reusable_udp_socket(port: u16, reuse_port: bool) -> io::Result<UdpSocket> {
    use std::os::unix::io::FromRawFd;

    // SAFETY: Standard POSIX UDP socket creation + setsockopt + bind.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let one: libc::c_int = 1;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&one as *const libc::c_int).cast::<libc::c_void>(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        if reuse_port {
            #[cfg(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "linux",
                target_os = "android",
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd"
            ))]
            {
                let _ = libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEPORT,
                    (&one as *const libc::c_int).cast::<libc::c_void>(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        addr.sin_addr = libc::in_addr { s_addr: 0 };
        if libc::bind(
            fd,
            (&addr as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) != 0
        {
            let err = io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        Ok(UdpSocket::from_raw_fd(fd))
    }
}

#[cfg(not(unix))]
fn bind_reusable_udp_socket(port: u16, _reuse_port: bool) -> io::Result<UdpSocket> {
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))
}

fn bind_mdns_socket() -> io::Result<UdpSocket> {
    let sock = bind_reusable_udp_socket(MDNS_PORT, true)?;
    sock.join_multicast_v4(&MDNS_MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED)?;
    sock.set_read_timeout(Some(Duration::from_millis(150)))?;
    Ok(sock)
}

fn spawn_mdns_responder(
    announcement: LanHostAnnouncement,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let sock = bind_mdns_socket().ok()?;
    let response_packet = build_mdns_announcement_packet(&announcement);
    let multicast_dest = SocketAddr::from((MDNS_MULTICAST_ADDR, MDNS_PORT));
    let _ = sock.send_to(&response_packet, multicast_dest);

    std::thread::Builder::new()
        .name("nola-mdns-responder".into())
        .spawn(move || {
            let mut buf = [0u8; 2048];
            while !stop.load(Ordering::Acquire) {
                match sock.recv_from(&mut buf) {
                    Ok((n, _peer)) => {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if mdns_query_matches_nola(&buf[..n]) {
                            let _ = sock.send_to(&response_packet, multicast_dest);
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
        })
        .ok()
}

fn spawn_udp_responder_socket(
    port: u16,
    announcement: LanHostAnnouncement,
    stop: Arc<AtomicBool>,
) -> io::Result<(SocketAddr, JoinHandle<()>)> {
    let sock = if port == 0 {
        UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?
    } else {
        bind_reusable_udp_socket(port, false)?
    };
    sock.set_read_timeout(Some(Duration::from_millis(100)))?;
    let local_addr = sock.local_addr()?;
    let payload = serde_json::to_vec(&announcement.to_discovered_host())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let handle = std::thread::Builder::new()
        .name("nola-udp-discovery".into())
        .spawn(move || {
            let mut buf = [0u8; 512];
            while !stop.load(Ordering::Acquire) {
                match sock.recv_from(&mut buf) {
                    Ok((n, peer)) => {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        let msg = &buf[..n];
                        if msg == UDP_DISCOVERY_PROBE
                            || msg.strip_suffix(b"\n") == Some(UDP_DISCOVERY_PROBE)
                        {
                            let _ = sock.send_to(&payload, peer);
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
        })?;
    Ok((local_addr, handle))
}

/// Background LAN discovery advertiser (mDNS `_nola._tcp.local.` + UDP JSON discovery).
/// Stops cleanly on `Drop`.
pub struct LanDiscoveryAdvertiser {
    stop: Arc<AtomicBool>,
    udp_addr: Option<SocketAddr>,
    handles: Vec<JoinHandle<()>>,
}

impl LanDiscoveryAdvertiser {
    /// Start both mDNS (`224.0.0.251:5353`) and UDP JSON (`0.0.0.0:45353`) responders.
    /// Port conflicts or sandbox restrictions are handled non-fatally.
    pub fn start(announcement: LanHostAnnouncement) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        let mut udp_addr = None;

        if let Ok((addr, handle)) =
            spawn_udp_responder_socket(UDP_DISCOVERY_PORT, announcement.clone(), Arc::clone(&stop))
        {
            udp_addr = Some(addr);
            handles.push(handle);
        }

        if let Some(handle) = spawn_mdns_responder(announcement, Arc::clone(&stop)) {
            handles.push(handle);
        }

        Self {
            stop,
            udp_addr,
            handles,
        }
    }

    /// Return the bound UDP discovery address if the UDP responder started.
    pub fn udp_local_addr(&self) -> Option<SocketAddr> {
        self.udp_addr
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Send a tiny loopback wakeup datagram so the UDP listener exits immediately.
        if let Some(addr) = self.udp_addr {
            if let Ok(wake) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
                let _ = wake.send_to(&[0u8], (Ipv4Addr::LOCALHOST, addr.port()));
            }
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for LanDiscoveryAdvertiser {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Start only the UDP JSON discovery responder on a specific port (pass `0` for an ephemeral port).
pub fn start_udp_responder_on_port(
    port: u16,
    announcement: LanHostAnnouncement,
) -> io::Result<LanDiscoveryAdvertiser> {
    let stop = Arc::new(AtomicBool::new(false));
    let (addr, handle) = spawn_udp_responder_socket(port, announcement, Arc::clone(&stop))?;
    Ok(LanDiscoveryAdvertiser {
        stop,
        udp_addr: Some(addr),
        handles: vec![handle],
    })
}

/// Discover Nola hosts on the local network via UDP JSON discovery (`NOLA_DISCOVER_V1`).
pub fn discover_lan_hosts(timeout_ms: u64) -> Vec<DiscoveredLanHost> {
    discover_lan_hosts_on_port(
        SocketAddr::from((Ipv4Addr::BROADCAST, UDP_DISCOVERY_PORT)),
        timeout_ms,
    )
}

/// Send `NOLA_DISCOVER_V1` to `target_addr`, collect unique `DiscoveredLanHost` replies
/// by `host_id` until `timeout_ms` elapses, and return deterministically sorted results.
pub fn discover_lan_hosts_on_port(
    target_addr: SocketAddr,
    timeout_ms: u64,
) -> Vec<DiscoveredLanHost> {
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    if let IpAddr::V4(v4) = target_addr.ip() {
        if v4.is_broadcast() {
            let _ = sock.set_broadcast(true);
        }
    }
    if sock.send_to(UDP_DISCOVERY_PROBE, target_addr).is_err() {
        return Vec::new();
    }

    let capped_ms = timeout_ms.clamp(20, 5_000);
    let deadline = Instant::now() + Duration::from_millis(capped_ms);
    let mut found: BTreeMap<String, DiscoveredLanHost> = BTreeMap::new();
    let mut buf = [0u8; 4096];

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        let wait = remaining.min(Duration::from_millis(100));
        let _ = sock.set_read_timeout(Some(wait));

        match sock.recv_from(&mut buf) {
            Ok((n, _peer)) => {
                if let Ok(host) = serde_json::from_slice::<DiscoveredLanHost>(&buf[..n]) {
                    if !host.host_id.trim().is_empty() && !host.origin.trim().is_empty() {
                        found.entry(host.host_id.clone()).or_insert(host);
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }

    sort_discovered_hosts(found.into_values().collect())
}

/// Merge discovered hosts with an optional self host record, deduplicating by `host_id`
/// and returning deterministically sorted results.
pub fn merge_discovered_hosts(
    hosts: Vec<DiscoveredLanHost>,
    self_host: Option<DiscoveredLanHost>,
) -> Vec<DiscoveredLanHost> {
    let mut by_id: BTreeMap<String, DiscoveredLanHost> = BTreeMap::new();
    for host in hosts {
        if !host.host_id.trim().is_empty() {
            by_id.entry(host.host_id.clone()).or_insert(host);
        }
    }
    if let Some(local) = self_host {
        if !local.host_id.trim().is_empty() {
            by_id.entry(local.host_id.clone()).or_insert(local);
        }
    }
    sort_discovered_hosts(by_id.into_values().collect())
}

fn sort_discovered_hosts(mut hosts: Vec<DiscoveredLanHost>) -> Vec<DiscoveredLanHost> {
    hosts.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.host_id.cmp(&b.host_id))
    });
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_announcement() -> LanHostAnnouncement {
        LanHostAnnouncement {
            host_id: "nola-host-abcdef0123456789".to_string(),
            name: "Studio Mac".to_string(),
            ip: Ipv4Addr::new(192, 168, 1, 42),
            port: 5001,
            version: "2.0.0".to_string(),
            tailcat: true,
        }
    }

    #[test]
    fn rank_lan_ipv4_candidates_prioritizes_rfc1918_over_link_local_and_rejects_invalid() {
        let candidates = vec![
            Ipv4Addr::new(0, 0, 0, 0),
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(224, 0, 0, 251),
            Ipv4Addr::new(255, 255, 255, 255),
            Ipv4Addr::new(169, 254, 12, 34),
            Ipv4Addr::new(100, 64, 0, 2),
            Ipv4Addr::new(192, 168, 1, 20),
            Ipv4Addr::new(10, 0, 0, 5),
            Ipv4Addr::new(172, 16, 8, 9),
            Ipv4Addr::new(192, 168, 1, 20), // duplicate
        ];

        let ranked = rank_lan_ipv4_candidates(&candidates);
        assert_eq!(
            ranked,
            vec![
                Ipv4Addr::new(192, 168, 1, 20),
                Ipv4Addr::new(10, 0, 0, 5),
                Ipv4Addr::new(172, 16, 8, 9),
                Ipv4Addr::new(100, 64, 0, 2),
            ],
            "RFC1918 must come first, link-local must be excluded when RFC1918 exists, and invalid/loopback rejected"
        );

        // When only link-local and invalid exist, link-local is retained as last resort.
        let link_local_only = rank_lan_ipv4_candidates(&[
            Ipv4Addr::new(0, 0, 0, 0),
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(169, 254, 42, 7),
        ]);
        assert_eq!(link_local_only, vec![Ipv4Addr::new(169, 254, 42, 7)]);
    }

    #[test]
    fn mdns_announcement_packet_encodes_records_and_never_contains_secrets() {
        let info = sample_announcement();
        let packet = build_mdns_announcement_packet(&info);

        // Header checks: QR=1, AA=1 (0x8400), QDCOUNT=0, ANCOUNT=4
        assert!(packet.len() > 12);
        assert_eq!(u16::from_be_bytes([packet[2], packet[3]]), 0x8400);
        assert_eq!(u16::from_be_bytes([packet[4], packet[5]]), 0);
        assert_eq!(u16::from_be_bytes([packet[6], packet[7]]), 4);

        // Walk all 4 resource records (PTR, SRV, TXT, A)
        let mut offset = 12usize;
        let mut rr_types = Vec::new();
        let mut saw_txt = Vec::new();
        let mut saw_a = None;
        let mut saw_srv_port = None;

        for _ in 0..4 {
            let (name, next) = decode_dns_name(&packet, offset).expect("valid RR name");
            assert!(!name.is_empty());
            let rr_type = u16::from_be_bytes([packet[next], packet[next + 1]]);
            let rdlen = u16::from_be_bytes([packet[next + 8], packet[next + 9]]) as usize;
            let rdata_start = next + 10;
            let rdata = &packet[rdata_start..rdata_start + rdlen];
            rr_types.push(rr_type);

            match rr_type {
                DNS_TYPE_PTR => {
                    assert_eq!(name, "_nola._tcp.local");
                    let (target, _) = decode_dns_name(rdata, 0).expect("valid PTR target");
                    assert_eq!(target, "Studio Mac._nola._tcp.local");
                }
                DNS_TYPE_SRV => {
                    assert_eq!(name, "Studio Mac._nola._tcp.local");
                    saw_srv_port = Some(u16::from_be_bytes([rdata[4], rdata[5]]));
                    let (target, _) = decode_dns_name(rdata, 6).expect("valid SRV target");
                    assert_eq!(target, "studio-mac.local");
                }
                DNS_TYPE_TXT => {
                    let mut pos = 0;
                    while pos < rdata.len() {
                        let len = rdata[pos] as usize;
                        pos += 1;
                        let s = std::str::from_utf8(&rdata[pos..pos + len]).unwrap();
                        saw_txt.push(s.to_string());
                        pos += len;
                    }
                }
                DNS_TYPE_A => {
                    assert_eq!(name, "studio-mac.local");
                    assert_eq!(rdata.len(), 4);
                    saw_a = Some(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]));
                }
                other => panic!("unexpected RR type {other}"),
            }
            offset = rdata_start + rdlen;
        }
        assert_eq!(offset, packet.len());
        assert_eq!(
            rr_types,
            vec![DNS_TYPE_PTR, DNS_TYPE_SRV, DNS_TYPE_TXT, DNS_TYPE_A]
        );
        assert_eq!(saw_srv_port, Some(5001));
        assert_eq!(saw_a, Some(Ipv4Addr::new(192, 168, 1, 42)));
        assert_eq!(
            saw_txt,
            vec![
                "v=1",
                "host_id=nola-host-abcdef0123456789",
                "name=Studio Mac",
                "port=5001",
                "tailcat=1",
            ]
        );

        // Security invariant: no access_token or secret keys in wire bytes.
        let lossy = String::from_utf8_lossy(&packet).to_ascii_lowercase();
        assert!(!lossy.contains("access_token"));
        assert!(!lossy.contains("bearer"));
        assert!(!lossy.contains("secret"));

        // Response packet must NOT be matched as a query; standard query MUST match.
        assert!(!mdns_query_matches_nola(&packet));
        let query = build_mdns_nola_query_packet();
        assert!(mdns_query_matches_nola(&query));
    }

    #[test]
    fn udp_loopback_discovery_round_trip_and_clean_drop() {
        let announcement = sample_announcement();
        let expected = announcement.to_discovered_host();

        let responder =
            start_udp_responder_on_port(0, announcement).expect("bind ephemeral UDP responder");
        let port = responder.udp_local_addr().expect("bound UDP addr").port();
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

        let hosts = discover_lan_hosts_on_port(target, 250);
        assert_eq!(hosts, vec![expected]);

        // Verify JSON serialization never exposes access_token.
        let serialized = serde_json::to_string(&hosts[0]).unwrap();
        assert!(!serialized.contains("access_token"));

        // Dropping responder stops it cleanly; subsequent discovery receives nothing.
        drop(responder);
        let after_drop = discover_lan_hosts_on_port(target, 60);
        assert!(after_drop.is_empty());
    }

    #[test]
    fn merge_discovered_hosts_deduplicates_and_sorts() {
        let a = sample_announcement().to_discovered_host();
        let b = DiscoveredLanHost {
            host_id: "nola-host-1111".to_string(),
            name: "Alpha Box".to_string(),
            origin: "http://192.168.1.10:5001".to_string(),
            host: "192.168.1.10".to_string(),
            port: 5001,
            version: "2.0.0".to_string(),
            tailcat: false,
        };
        let merged = merge_discovered_hosts(vec![a.clone(), b.clone()], Some(a.clone()));
        assert_eq!(merged, vec![b, a]);
    }
}
