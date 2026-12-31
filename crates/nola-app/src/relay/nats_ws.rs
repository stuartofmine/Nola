// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust RFC 6455 WebSocket + Official NATS Core Protocol Client for RFC-002 Relays.
//! Supports `wss://` (OS-native TLS on macOS/Windows; rustls+webpki-roots on Linux/Android)
//! and loopback `ws://` for local E2E, with strict `NOLA_RELAYS` full-replacement validation.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;
use url::Url;

pub const DEFAULT_PUBLIC_RELAYS: [&str; 4] = [
    "wss://r1.relay.nola.top:8443/ws",
    "wss://r2.relay.nola.top/ws",
    "wss://r3.relay.nola.top:8443/ws",
    "wss://r4.relay.nola.top:8443/ws",
];

const PING_EVERY: Duration = Duration::from_secs(20);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// An answer waits behind what is still being sent, so a slow uplink gets more time.
const SLOWEST_BYTES_PER_SEC: u64 = 16 * 1024;
const LOOK_AT_NETWORK_EVERY: Duration = Duration::from_secs(3);

const MAX_WS_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

fn is_public_default_relay_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    lower == "relay.nola.top" || lower.ends_with(".relay.nola.top")
}

fn is_private_or_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

/// Validates a relay list under RFC-002 Section 3.1 full-replacement rules:
/// - Must contain 1..=8 valid `wss://` (or loopback/private `ws://`) URLs without credentials.
/// - Strictly forbids mixing private/loopback self-hosted nodes with public `*.relay.nola.top` relays.
pub fn validate_relay_list(relays: &[String]) -> Result<Vec<String>, String> {
    if relays.is_empty() || relays.len() > 8 {
        return Err("relay list must contain between 1 and 8 URLs".into());
    }
    let mut out = Vec::with_capacity(relays.len());
    let mut has_public_default = false;
    let mut has_private_or_ws = false;
    for raw in relays {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = Url::parse(trimmed).map_err(|e| format!("invalid relay url '{trimmed}': {e}"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
            return Err(format!("relay url must not contain credentials or fragment: '{trimmed}'"));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| format!("relay url missing host: '{trimmed}'"))?;
        let private = is_private_or_loopback_host(host);
        match parsed.scheme() {
            "wss" => {}
            "ws" if private => {}
            other => {
                return Err(format!(
                    "relay url '{trimmed}' uses unsupported scheme '{other}' (wss:// required for public hosts)"
                ));
            }
        }
        if is_public_default_relay_host(host) {
            has_public_default = true;
        }
        if private || parsed.scheme() == "ws" {
            has_private_or_ws = true;
        }
        if !out.contains(&trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    if out.is_empty() {
        return Err("relay list is empty".into());
    }
    if has_public_default && has_private_or_ws {
        return Err(
            "cannot mix private/self-hosted relays with public *.relay.nola.top relays (use full replacement)"
                .into(),
        );
    }
    Ok(out)
}

pub fn resolve_default_relays() -> Vec<String> {
    if let Ok(raw) = std::env::var("NOLA_RELAYS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let items: Vec<String> = trimmed
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            return validate_relay_list(&items).unwrap_or_default();
        }
    }
    DEFAULT_PUBLIC_RELAYS.iter().map(|s| (*s).to_string()).collect()
}

/// Converts `wss://r1.relay.nola.top:8443/ws` -> `https://r1.relay.nola.top:8443` (or `ws://127.0.0.1:9001/ws` -> `http://127.0.0.1:9001`).
pub fn relay_ws_to_http_origin(ws_url: &str) -> Result<String, String> {
    let parsed = Url::parse(ws_url).map_err(|e| format!("invalid relay ws url: {e}"))?;
    let scheme = match parsed.scheme() {
        "wss" => "https",
        "ws" => "http",
        other => return Err(format!("unsupported ws scheme '{other}'")),
    };
    let host = parsed.host_str().ok_or("relay ws url missing host")?;
    let origin = match parsed.port() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    };
    Ok(origin)
}

enum WsTransport {
    Plain(TcpStream),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    NativeTls(Box<native_tls::TlsStream<TcpStream>>),
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Rustls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl WsTransport {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::NativeTls(s) => s.get_ref(),
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::Rustls(s) => s.get_ref(),
        }
    }
}

impl Read for WsTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::NativeTls(s) => s.read(buf),
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::Rustls(s) => s.read(buf),
        }
    }
}

impl Write for WsTransport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::NativeTls(s) => s.write(buf),
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::Rustls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::NativeTls(s) => s.flush(),
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::Rustls(s) => s.flush(),
        }
    }
}

#[derive(Debug)]
pub enum NatsEvent {
    Msg {
        subject: String,
        payload: Vec<u8>,
    },
    Pong,
    Err(String),
    Closed,
}

pub struct NatsWsClient {
    stream: WsTransport,
    ws_frame: Vec<u8>,
    ws_fragments: Option<Vec<u8>>,
    nats_buf: Vec<u8>,
    next_sid: u64,
    path: Option<(SocketAddr, IpAddr)>,
    looked_at: Instant,
    looked_wall: std::time::SystemTime,
    heard_at: Instant,
    ping_at: Instant,
    /// What was sent since the relay was last heard, and since when a ping waits for its answer.
    unheard_bytes: u64,
    waiting_since: Option<Instant>,
}

/// Why a connection that reports no error is given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone { NetworkChanged, Silent }

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { Self::NetworkChanged => "the network of this device changed", Self::Silent => "the relay stopped answering" })
    }
}

/// The address this device would use now to reach `peer`. Sends nothing.
/// Returns `Ok(Some(ip))` when routed, `Ok(None)` when route was explicitly lost (`ENETUNREACH`/`EHOSTUNREACH`/`ENETDOWN`),
/// and `Err(())` for unrelated local socket errors.
fn address_towards(peer: SocketAddr) -> Result<Option<IpAddr>, ()> {
    let any: IpAddr = if peer.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let probe = UdpSocket::bind((any, 0)).map_err(|_| ())?;
    match probe.connect(peer) {
        Ok(()) => Ok(probe.local_addr().ok().map(|a| a.ip())),
        Err(e) => {
            let lost = matches!(
                e.raw_os_error(),
                Some(50 | 51 | 65 | 100 | 101 | 113) // ENETDOWN / ENETUNREACH / EHOSTUNREACH across macOS/iOS & Linux
            );
            if lost { Ok(None) } else { Err(()) }
        }
    }
}

impl NatsWsClient {
    pub fn connect(
        ws_url: &str,
        auth_token: &str,
        client_name: &str,
        connect_timeout: Duration,
    ) -> Result<Self, String> {
        let parsed = Url::parse(ws_url).map_err(|e| format!("invalid ws url: {e}"))?;
        let use_tls = match parsed.scheme() {
            "wss" => true,
            "ws" => false,
            other => return Err(format!("unsupported ws scheme '{other}'")),
        };
        let host = parsed.host_str().ok_or("ws url missing host")?;
        let port = parsed.port().unwrap_or(if use_tls { 443 } else { 80 });
        let mut addrs: Vec<_> = format!("{host}:{port}")
            .to_socket_addrs()
            .map_err(|e| format!("dns resolve failed: {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err("no socket address resolved".into());
        }
        // Prefer IPv4 first so blackholed IPv6 routes on mobile Wi-Fi/cellular
        // do not exhaust the per-relay connection timeout budget.
        addrs.sort_by_key(|a| if a.is_ipv4() { 0u8 } else { 1u8 });
        let deadline = std::time::Instant::now() + connect_timeout;
        let per_addr_cap = if addrs.len() > 1 {
            (connect_timeout / 2).max(Duration::from_millis(1200))
        } else {
            connect_timeout
        };
        let mut last_err = None;
        let mut tcp_opt = None;
        for addr in addrs {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match TcpStream::connect_timeout(&addr, remaining.min(per_addr_cap)) {
                Ok(stream) => {
                    tcp_opt = Some(stream);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let tcp = tcp_opt.ok_or_else(|| {
            format!(
                "tcp connect failed: {}",
                last_err.map(|e| e.to_string()).unwrap_or_else(|| "no reachable address".into())
            )
        })?;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_write_timeout(Some(connect_timeout));
        let _ = tcp.set_read_timeout(Some(connect_timeout));

        let mut stream = if use_tls {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                let connector = native_tls::TlsConnector::new()
                    .map_err(|e| format!("tls init failed: {e}"))?;
                WsTransport::NativeTls(Box::new(
                    connector
                        .connect(host, tcp)
                        .map_err(|e| format!("tls handshake failed: {e}"))?,
                ))
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let mut root_store = rustls::RootCertStore::empty();
                root_store.add_trust_anchors(webpki_roots::TLS_SERVER_ROOTS.iter().map(|ta| {
                    rustls::OwnedTrustAnchor::from_subject_spki_name_constraints(
                        ta.subject,
                        ta.spki,
                        ta.name_constraints,
                    )
                }));
                let cfg = rustls::ClientConfig::builder()
                    .with_safe_defaults()
                    .with_root_certificates(root_store)
                    .with_no_client_auth();
                let server_name = rustls::ServerName::try_from(host)
                    .map_err(|_| format!("invalid tls server name '{host}'"))?;
                let conn = rustls::ClientConnection::new(std::sync::Arc::new(cfg), server_name)
                    .map_err(|e| format!("rustls init failed: {e}"))?;
                WsTransport::Rustls(Box::new(rustls::StreamOwned::new(conn, tcp)))
            }
        } else {
            WsTransport::Plain(tcp)
        };

        let mut key_bytes = [0u8; 16];
        let _ = SystemRandom::new().fill(&mut key_bytes);
        let ws_key = BASE64_STD.encode(key_bytes);

        let mut path_q = if parsed.path().is_empty() {
            "/".to_string()
        } else {
            parsed.path().to_string()
        };
        if let Some(q) = parsed.query() {
            path_q.push('?');
            path_q.push_str(q);
        }
        let host_hdr = if (use_tls && port == 443) || (!use_tls && port == 80) {
            host.to_string()
        } else {
            format!("{host}:{port}")
        };
        let req = format!(
            "GET {path_q} HTTP/1.1\r\nHost: {host_hdr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .and_then(|_| stream.flush())
            .map_err(|e| format!("ws handshake write failed: {e}"))?;

        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            if header_buf.len() > 16_384 {
                return Err("ws handshake response header too large".into());
            }
            stream
                .read_exact(&mut byte)
                .map_err(|e| format!("ws handshake read failed: {e}"))?;
            header_buf.push(byte[0]);
        }
        let header_str = String::from_utf8_lossy(&header_buf);
        let status_line = header_str.lines().next().unwrap_or("");
        if !status_line.contains("101") {
            return Err(format!("ws upgrade rejected: {status_line}"));
        }
        let expected_accept = BASE64_STD.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        if !header_str.lines().any(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                k.eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept
            })
        }) {
            return Err("ws Sec-WebSocket-Accept mismatch".into());
        }

        let (path, now) = (stream.tcp().peer_addr().and_then(|peer| Ok((peer, stream.tcp().local_addr()?.ip()))).ok(), Instant::now());
        let mut client = Self {
            stream,
            path,
            looked_at: now,
            looked_wall: std::time::SystemTime::now(),
            heard_at: now,
            ping_at: now + PING_EVERY,
            unheard_bytes: 0,
            waiting_since: None,
            ws_frame: Vec::with_capacity(4096),
            ws_fragments: None,
            nats_buf: Vec::with_capacity(4096),
            next_sid: 1,
        };

        // 1. Read server INFO line.
        client.wait_for_nats_info()?;

        // 2. Send CONNECT + PING and wait for PONG (or -ERR from Auth Callout).
        let connect_json = json!({
            "verbose": false,
            "pedantic": false,
            "tls_required": false,
            "name": client_name,
            "lang": "rust",
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": 1,
            "auth_token": auth_token,
        });
        let connect_wire = format!("CONNECT {connect_json}\r\nPING\r\n");
        client.send_ws_frame(0x2, connect_wire.as_bytes())?;

        loop {
            match client.poll_event()? {
                Some(NatsEvent::Pong) => break,
                Some(NatsEvent::Err(msg)) => return Err(format!("nats auth rejected: {msg}")),
                Some(NatsEvent::Closed) => return Err("nats connection closed during auth".into()),
                Some(NatsEvent::Msg { .. }) => {}
                None => return Err("nats auth handshake timed out".into()),
            }
        }
        Ok(client)
    }

    pub fn set_read_timeout(&self, dur: Option<Duration>) {
        let _ = self.stream.tcp().set_read_timeout(dur);
    }

    pub fn subscribe(&mut self, subject: &str) -> Result<u64, String> {
        let sid = self.next_sid;
        self.next_sid += 1;
        let cmd = format!("SUB {subject} {sid}\r\n");
        self.send_ws_frame(0x2, cmd.as_bytes())?;
        Ok(sid)
    }

    pub fn publish(&mut self, subject: &str, payload: &[u8]) -> Result<(), String> {
        let mut frame = Vec::with_capacity(subject.len() + payload.len() + 32);
        let _ = write!(&mut frame, "PUB {subject} {}\r\n", payload.len());
        frame.extend_from_slice(payload);
        frame.extend_from_slice(b"\r\n");
        self.send_ws_frame(0x2, &frame)?;
        // Someone waits for what this brings, so do not leave a silent relay for the usual time.
        self.ping_at = self.ping_at.min(self.heard_at + Duration::from_secs(5));
        Ok(())
    }

    fn ping(&mut self) -> Result<(), String> {
        self.send_ws_frame(0x2, b"PING\r\n")?;
        self.waiting_since = Some(Instant::now());
        Ok(())
    }

    /// Call between polls. TCP itself needs about 15 minutes to notice that the other side
    /// is out of reach, for example after this device slept or joined another network.
    pub fn check_alive(&mut self) -> Result<(), Gone> {
        let mono_elapsed = self.looked_at.elapsed();
        let wall_now = std::time::SystemTime::now();
        let wall_jump = wall_now
            .duration_since(self.looked_wall)
            .ok()
            .and_then(|w| w.checked_sub(mono_elapsed))
            .is_some_and(|gap| gap >= Duration::from_secs(5));
        if wall_jump {
            // OS sleep/Doze paused `Instant`; probe immediately instead of waiting up to 30s.
            self.looked_at = Instant::now();
            self.looked_wall = wall_now;
            self.ping_at = self.looked_at;
        }
        if wall_jump || mono_elapsed >= LOOK_AT_NETWORK_EVERY {
            self.looked_at = Instant::now();
            self.looked_wall = wall_now;
            if let Some((peer, ours)) = self.path {
                match address_towards(peer) {
                    Ok(None) => return Err(Gone::NetworkChanged),
                    Ok(Some(now)) if now != ours => return Err(Gone::NetworkChanged),
                    _ => {}
                }
            }
        }
        match self.waiting_since {
            Some(since) if since.elapsed() > ANSWER_WITHIN + Duration::from_secs(self.unheard_bytes / SLOWEST_BYTES_PER_SEC) => Err(Gone::Silent),
            None if Instant::now() >= self.ping_at => self.ping().map_err(|_| Gone::Silent),
            _ => Ok(()),
        }
    }

    fn wait_for_nats_info(&mut self) -> Result<(), String> {
        loop {
            if let Some(pos) = find_crlf(&self.nats_buf) {
                let line = String::from_utf8_lossy(&self.nats_buf[..pos]).to_string();
                self.nats_buf.drain(..pos + 2);
                if line.starts_with("INFO ") {
                    return Ok(());
                }
                if line.starts_with("-ERR ") {
                    return Err(format!("nats server error before INFO: {line}"));
                }
                continue;
            }
            if !self.pump_one_ws_frame()? {
                return Err("nats INFO timed out or closed".into());
            }
        }
    }

    /// Returns `Ok(None)` on socket read timeout; otherwise returns the next NATS protocol event.
    pub fn poll_event(&mut self) -> Result<Option<NatsEvent>, String> {
        loop {
            if let Some(ev) = self.try_parse_buffered()? {
                return Ok(Some(ev));
            }
            match self.pump_one_ws_frame() {
                Ok(true) => continue,
                Ok(false) => return Ok(None),
                Err(e) if e == "ws_closed" => return Ok(Some(NatsEvent::Closed)),
                Err(e) => return Err(e),
            }
        }
    }

    fn try_parse_buffered(&mut self) -> Result<Option<NatsEvent>, String> {
        loop {
            let Some(pos) = find_crlf(&self.nats_buf) else {
                return Ok(None);
            };
            let line = String::from_utf8_lossy(&self.nats_buf[..pos]).to_string();
            if line == "PING" {
                self.nats_buf.drain(..pos + 2);
                self.send_ws_frame(0x2, b"PONG\r\n")?;
                continue;
            }
            if line == "PONG" {
                self.nats_buf.drain(..pos + 2);
                return Ok(Some(NatsEvent::Pong));
            }
            if line == "+OK" || line.starts_with("INFO ") {
                self.nats_buf.drain(..pos + 2);
                continue;
            }
            if let Some(err_txt) = line.strip_prefix("-ERR ") {
                self.nats_buf.drain(..pos + 2);
                return Ok(Some(NatsEvent::Err(err_txt.trim_matches('\'').to_string())));
            }
            if let Some(rest) = line.strip_prefix("MSG ") {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                if parts.len() < 3 {
                    self.nats_buf.drain(..pos + 2);
                    continue;
                }
                let subject = parts[0].to_string();
                let byte_len: usize = parts
                    .last()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| format!("malformed NATS MSG length: {line}"))?;
                let total_needed = pos + 2 + byte_len + 2;
                if self.nats_buf.len() < total_needed {
                    return Ok(None);
                }
                let payload = self.nats_buf[pos + 2..pos + 2 + byte_len].to_vec();
                self.nats_buf.drain(..total_needed);
                return Ok(Some(NatsEvent::Msg { subject, payload }));
            }
            // Skip unknown control line defensively
            self.nats_buf.drain(..pos + 2);
        }
    }

    fn send_ws_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut mask = [0u8; 4];
        let _ = SystemRandom::new().fill(&mut mask);
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 65_535 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.unheard_bytes += frame.len() as u64;
        self.stream
            .write_all(&frame)
            .and_then(|_| self.stream.flush())
            .map_err(|e| format!("ws send failed: {e}"))
    }

    // The socket timeout is a polling interval, not a frame deadline. Unlike
    // read_exact, read_to_end keeps every byte read before a timeout. Limit the
    // reader to the current field so a new poll can resume at any byte boundary.
    fn read_ws_through(&mut self, end: usize) -> Result<bool, String> {
        if self.ws_frame.len() >= end {
            return Ok(true);
        }
        let remaining = end - self.ws_frame.len();
        let mut field = (&mut self.stream).take(remaining as u64);
        let read = field.read_to_end(&mut self.ws_frame);
        if self.ws_frame.len() > end - remaining {
            let now = Instant::now();
            (self.heard_at, self.ping_at, self.unheard_bytes, self.waiting_since) = (now, now + PING_EVERY, 0, None);
        }
        match read {
            Ok(n) if n == remaining => Ok(true),
            Ok(_) => Err("ws_closed".into()),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                Ok(false)
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err("ws_closed".into()),
            Err(e) => Err(format!("ws read failed: {e}")),
        }
    }

    /// Expose only complete WebSocket messages to the NATS parser, even when a
    /// poll ends between continuation frames or an intervening ping/pong.
    fn pump_one_ws_frame(&mut self) -> Result<bool, String> {
        loop {
            if !self.read_ws_through(2)? {
                return Ok(false);
            }
            let fin = self.ws_frame[0] & 0x80 != 0;
            let opcode = self.ws_frame[0] & 0x0f;
            let masked = self.ws_frame[1] & 0x80 != 0;
            let len_tag = self.ws_frame[1] & 0x7f;
            let len_end = match len_tag {
                126 => 4,
                127 => 10,
                _ => 2,
            };
            let header = len_end + if masked { 4 } else { 0 };
            if !self.read_ws_through(header)? {
                return Ok(false);
            }
            let len = match len_tag {
                126 => u16::from_be_bytes(self.ws_frame[2..4].try_into().unwrap()) as u64,
                127 => u64::from_be_bytes(self.ws_frame[2..10].try_into().unwrap()),
                n => u64::from(n),
            };
            if len > MAX_WS_PAYLOAD_BYTES as u64 {
                return Err(format!("ws frame exceeds limit: {len}"));
            }
            if opcode >= 0x8 && (!fin || len > 125) {
                return Err("invalid ws control frame".into());
            }
            if !self.read_ws_through(header + len as usize)? {
                return Ok(false);
            }
            let (head, payload) = self.ws_frame.split_at_mut(header);
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= head[len_end + i % 4];
                }
            }
            match opcode {
                0x8 => return Err("ws_closed".into()),
                0x9 => {
                    let pong = payload.to_vec();
                    self.send_ws_frame(0xA, &pong)?;
                }
                0xA => {}
                0x0 if self.ws_fragments.is_none() => return Err("unexpected ws continuation".into()),
                0x1 | 0x2 if self.ws_fragments.is_some() => return Err("missing ws continuation".into()),
                0x0..=0x2 => {
                    if fin && self.ws_fragments.is_none() {
                        self.nats_buf.extend_from_slice(payload);
                    } else {
                        let parts = self.ws_fragments.get_or_insert_with(Vec::new);
                        if parts.len() + payload.len() > MAX_WS_PAYLOAD_BYTES {
                            return Err("ws fragmented message exceeds limit".into());
                        }
                        parts.extend_from_slice(payload);
                        if fin {
                            self.nats_buf.append(parts);
                            self.ws_fragments = None;
                        }
                    }
                    if fin {
                        self.ws_frame.clear();
                        return Ok(true);
                    }
                }
                _ => return Err("unsupported ws opcode".into()),
            }
            self.ws_frame.clear();
        }
    }
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}
