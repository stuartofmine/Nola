// SPDX-License-Identifier: Apache-2.0
//! Ordered Single-Relay Client & Worker Connector (`r1 -> r2 -> r3`, 3s timeout + 0–500ms jitter +
//! 5-min higher-priority failback probe) + Local Loopback HTTP/SSE Proxy for CLI, iOS, Android & macOS.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use nola_types::new_id;
use serde_json::{json, Value};
use tiny_http::{Header, Response, Server, StatusCode};

use super::crypto::{
    base64url_encode, build_peer_auth_token, derive_session_key, generate_x25519_keypair,
    open_relay_frame, random_bytes, seal_relay_frame, RelayEncryptedFrame,
};
use super::nats_ws::{relay_ws_to_http_origin, NatsEvent, NatsWsClient};
use super::ParsedRelayPairing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const ACTIVE_PING_INTERVAL: Duration = Duration::from_secs(25);
const DEFAULT_FAILBACK_PROBE_MS: u64 = 5 * 60 * 1000;

struct OutboundFrame {
    subject: String,
    payload: Value,
}

enum PendingReply {
    Unary(mpsc::Sender<Result<Value, String>>),
    Chunked {
        status: u16,
        headers: Value,
        chunks: HashMap<usize, Vec<u8>>,
        total: usize,
        tx: mpsc::Sender<Result<Value, String>>,
    },
    Stream {
        meta_tx: Option<mpsc::Sender<Result<(u16, Value), String>>>,
        chunk_tx: mpsc::Sender<Option<Vec<u8>>>,
    },
}

struct ChunkedBodyReader {
    rx: mpsc::Receiver<Option<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl Read for ChunkedBodyReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(Some(chunk)) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Ok(None) | Err(_) => {
                    self.done = true;
                    return Ok(0);
                }
            }
        }
        let avail = &self.buf[self.pos..];
        let n = avail.len().min(out.len());
        out[..n].copy_from_slice(&avail[..n]);
        self.pos += n;
        Ok(n)
    }
}

/// Core E2EE NATS Relay Peer Session used by both `RelayClientTunnel` (mobile/CLI/native)
/// and `nola worker --relay-stdin` (worker).
pub struct RelayPeerSession {
    pub pairing: ParsedRelayPairing,
    pub session_key: [u8; 32],
    kem_pk_b64: String,
    stop: Arc<AtomicBool>,
    out_tx: mpsc::Sender<OutboundFrame>,
    pending: Arc<Mutex<HashMap<String, PendingReply>>>,
    active_relay_idx: Arc<AtomicUsize>,
    connected: Arc<AtomicBool>,
    tx_seq: Arc<AtomicU64>,
    last_snapshot: Arc<Mutex<Option<Value>>>,
    dispatch_notify: Arc<Mutex<Option<mpsc::Sender<Value>>>>,
}

impl RelayPeerSession {
    pub fn connect(pairing: ParsedRelayPairing) -> Result<Arc<Self>, String> {
        let (my_kem_sk, my_kem_pk) = generate_x25519_keypair()?;
        let session_key = derive_session_key(
            &my_kem_sk,
            &pairing.desktop_kem_pk,
            &pairing.pair_psk,
            &pairing.desktop_sign_pk,
        )?;
        let kem_pk_b64 = base64url_encode(&my_kem_pk);
        let (out_tx, out_rx) = mpsc::channel::<OutboundFrame>();
        let stop = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let active_relay_idx = Arc::new(AtomicUsize::new(0));
        let connected = Arc::new(AtomicBool::new(false));
        let tx_seq = Arc::new(AtomicU64::new(1));
        let last_snapshot = Arc::new(Mutex::new(None));
        let dispatch_notify = Arc::new(Mutex::new(None));

        let session = Arc::new(Self {
            pairing,
            session_key,
            kem_pk_b64,
            stop,
            out_tx,
            pending,
            active_relay_idx,
            connected,
            tx_seq,
            last_snapshot,
            dispatch_notify,
        });

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let sess_clone = Arc::clone(&session);
        let _ = std::thread::Builder::new()
            .name("nola-relay-peer".into())
            .spawn(move || {
                sess_clone.io_loop(out_rx, Some(ready_tx));
            });

        match ready_rx.recv_timeout(Duration::from_secs(12)) {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => {
                session.stop();
                Err(e)
            }
            Err(_) => {
                session.stop();
                Err("timed out connecting to any relay".into())
            }
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn active_relay_url(&self) -> String {
        let idx = self.active_relay_idx.load(Ordering::Acquire);
        self.pairing
            .relays
            .get(idx)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_relay_index(&self) -> usize {
        self.active_relay_idx.load(Ordering::Acquire)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn set_dispatch_listener(&self, tx: mpsc::Sender<Value>) {
        *self.dispatch_notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    }

    pub fn auth_token(&self) -> Result<String, String> {
        build_peer_auth_token(
            &self.pairing.role,
            &self.pairing.room_id,
            &self.pairing.device_id,
            &self.pairing.cap_ticket,
        )
    }

    /// Sends `mobile.hello` and waits for `state.snapshot` from Desktop.
    pub fn send_mobile_hello(&self, active_conversation_id: Option<&str>) -> Result<Value, String> {
        *self.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let subject = format!("nola.r.{}.cmd", self.pairing.room_id);
        let _ = self.out_tx.send(OutboundFrame {
            subject,
            payload: json!({
                "kind": "mobile.hello",
                "last_seq": self.tx_seq.load(Ordering::Acquire),
                "active_conversation_id": active_conversation_id,
            }),
        });
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if let Some(snap) = self
                .last_snapshot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
            {
                return Ok(snap);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Err("timed out waiting for desktop state.snapshot".into())
    }

    /// Executes an E2EE unary RPC (`worker.*` or `http.request` non-streaming) and awaits the reply.
    pub fn request_unary(
        &self,
        subject: String,
        mut payload: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let req_id = new_id();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("req_id".into(), json!(req_id));
        }
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req_id.clone(), PendingReply::Unary(tx));
        self.out_tx
            .send(OutboundFrame { subject, payload })
            .map_err(|_| "relay peer session closed".to_string())?;
        let res = rx
            .recv_timeout(timeout)
            .map_err(|_| "relay request timed out".to_string())?;
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&req_id);
        res
    }

    /// Executes an E2EE streaming HTTP/SSE request over Relay, returning `(status, headers, Read)`.
    pub fn request_stream(
        &self,
        subject: String,
        mut payload: Value,
        timeout: Duration,
    ) -> Result<(u16, Value, Box<dyn Read + Send>), String> {
        let req_id = new_id();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("req_id".into(), json!(req_id));
            obj.insert("stream".into(), json!(true));
        }
        let (meta_tx, meta_rx) = mpsc::channel();
        let (chunk_tx, chunk_rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                req_id.clone(),
                PendingReply::Stream {
                    meta_tx: Some(meta_tx),
                    chunk_tx,
                },
            );
        self.out_tx
            .send(OutboundFrame { subject, payload })
            .map_err(|_| "relay peer session closed".to_string())?;
        let (status, headers) = meta_rx
            .recv_timeout(timeout)
            .map_err(|_| "relay stream start timed out".to_string())??;
        let reader = ChunkedBodyReader {
            rx: chunk_rx,
            buf: Vec::new(),
            pos: 0,
            done: false,
        };
        Ok((status, headers, Box::new(reader)))
    }

    fn connect_ordered(&self, auth_token: &str) -> Result<(usize, NatsWsClient), String> {
        let mut last_err = "no relays configured".to_string();
        for (idx, url) in self.pairing.relays.iter().enumerate() {
            if self.stop.load(Ordering::Acquire) {
                return Err("stopped".into());
            }
            // 0..500ms jitter on failover attempts to prevent thundering herd.
            if idx > 0 {
                if let Ok(r) = random_bytes::<2>() {
                    let jitter_ms = u64::from(u16::from_le_bytes(r)) % 500;
                    std::thread::sleep(Duration::from_millis(jitter_ms));
                }
            }
            match NatsWsClient::connect(
                url,
                auth_token,
                &format!("nola-{}-{}", self.pairing.role, self.pairing.device_id),
                CONNECT_TIMEOUT,
            ) {
                Ok(client) => return Ok((idx, client)),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn probe_higher_priority_relay(&self, current_idx: usize) -> Option<usize> {
        if current_idx == 0 {
            return None;
        }
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .ok()?;
        for idx in 0..current_idx {
            let ws_url = self.pairing.relays.get(idx)?;
            let origin = relay_ws_to_http_origin(ws_url).ok()?;
            if client
                .get(format!("{origin}/healthz"))
                .send()
                .is_ok_and(|r| r.status().is_success())
            {
                return Some(idx);
            }
        }
        None
    }

    fn io_loop(
        self: &Arc<Self>,
        out_rx: mpsc::Receiver<OutboundFrame>,
        mut initial_ready: Option<mpsc::Sender<Result<(), String>>>,
    ) {
        let probe_interval = Duration::from_millis(
            self.pairing
                .probe_interval_ms
                .unwrap_or(DEFAULT_FAILBACK_PROBE_MS)
                .max(250),
        );
        while !self.stop.load(Ordering::Acquire) {
            let auth_token = match self.auth_token() {
                Ok(t) => t,
                Err(e) => {
                    if let Some(tx) = initial_ready.take() {
                        let _ = tx.send(Err(e));
                    }
                    return;
                }
            };
            let (idx, mut client) = match self.connect_ordered(&auth_token) {
                Ok(v) => v,
                Err(e) => {
                    self.connected.store(false, Ordering::Release);
                    if let Some(tx) = initial_ready.take() {
                        let _ = tx.send(Err(e));
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            let room = &self.pairing.room_id;
            let sub_ok = if self.pairing.role == "worker" {
                client
                    .subscribe(&format!("nola.r.{room}.jobs.{}", self.pairing.device_id))
                    .is_ok()
                    && client.subscribe(&format!("nola.r.{room}.jobs.dispatch")).is_ok()
            } else {
                client.subscribe(&format!("nola.r.{room}.state")).is_ok()
                    && client.subscribe(&format!("nola.r.{room}.log")).is_ok()
            };
            if !sub_ok {
                self.connected.store(false, Ordering::Release);
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            client.set_read_timeout(Some(Duration::from_millis(30)));
            self.active_relay_idx.store(idx, Ordering::Release);
            self.connected.store(true, Ordering::Release);
            if let Some(tx) = initial_ready.take() {
                let _ = tx.send(Ok(()));
            }

            let mut last_ping = Instant::now();
            let mut last_probe = Instant::now();

            while !self.stop.load(Ordering::Acquire) {
                let mut write_failed = false;
                while let Ok(out) = out_rx.try_recv() {
                    let seq = self.tx_seq.fetch_add(1, Ordering::Relaxed);
                    let bytes = serde_json::to_vec(&out.payload).unwrap_or_default();
                    let Ok(frame) = seal_relay_frame(
                        &self.session_key,
                        &self.pairing.room_id,
                        &self.pairing.role,
                        &self.pairing.device_id,
                        Some(self.kem_pk_b64.clone()),
                        &out.subject,
                        seq,
                        &bytes,
                    ) else {
                        continue;
                    };
                    let Ok(wire) = serde_json::to_vec(&frame) else {
                        continue;
                    };
                    if client.publish(&out.subject, &wire).is_err() {
                        write_failed = true;
                        break;
                    }
                }
                if write_failed {
                    break;
                }
                if last_ping.elapsed() >= ACTIVE_PING_INTERVAL {
                    if client.send_ping().is_err() {
                        break;
                    }
                    last_ping = Instant::now();
                }
                // Background probe of higher-priority relays when degraded (r2/r3) and idle.
                if idx > 0 && last_probe.elapsed() >= probe_interval {
                    last_probe = Instant::now();
                    let is_idle = self
                        .pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_empty();
                    if is_idle && self.probe_higher_priority_relay(idx).is_some() {
                        break;
                    }
                }

                match client.poll_event() {
                    Ok(Some(NatsEvent::Msg { subject, payload })) => {
                        self.handle_inbound(&subject, &payload);
                    }
                    Ok(Some(NatsEvent::Pong)) | Ok(None) => {}
                    Ok(Some(NatsEvent::Err(_))) | Ok(Some(NatsEvent::Closed)) | Err(_) => {
                        break;
                    }
                }
            }
            self.connected.store(false, Ordering::Release);
        }
    }

    fn handle_inbound(&self, subject: &str, raw: &[u8]) {
        // Lightweight unencrypted wakeup hint on jobs.dispatch for workers.
        if subject.ends_with(".jobs.dispatch") {
            if let Ok(v) = serde_json::from_slice::<Value>(raw) {
                if let Some(tx) = self
                    .dispatch_notify
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                {
                    let _ = tx.send(v);
                }
            }
            return;
        }

        let Ok(frame) = serde_json::from_slice::<RelayEncryptedFrame>(raw) else {
            return;
        };
        let Ok(plain) = open_relay_frame(&self.session_key, subject, &frame) else {
            return;
        };
        let Ok(msg) = serde_json::from_slice::<Value>(&plain) else {
            return;
        };
        let kind = msg.get("kind").and_then(Value::as_str).unwrap_or("");
        if kind == "state.snapshot" {
            *self.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
            return;
        }
        let Some(req_id) = msg.get("req_id").and_then(Value::as_str) else {
            return;
        };
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        match kind {
            "http.response" | "worker.reply" => {
                if let Some(PendingReply::Unary(tx)) = pending.remove(req_id) {
                    let _ = tx.send(Ok(msg));
                } else if let Some(PendingReply::Stream { mut meta_tx, chunk_tx }) = pending.remove(req_id) {
                    let status = msg["status"].as_u64().unwrap_or(500) as u16;
                    let headers = msg["headers"].clone();
                    if let Some(tx) = meta_tx.take() {
                        let _ = tx.send(Ok((status, headers)));
                    }
                    if let Some(b64) = msg["body_b64"].as_str() {
                        if let Ok(bytes) = BASE64_STD.decode(b64) {
                            let _ = chunk_tx.send(Some(bytes));
                        }
                    }
                    let _ = chunk_tx.send(None);
                }
            }
            "http.response_chunk" => {
                let idx = msg["chunk_index"].as_u64().unwrap_or(0) as usize;
                let total = msg["total_chunks"].as_u64().unwrap_or(1) as usize;
                let data = msg["body_b64"]
                    .as_str()
                    .and_then(|s| BASE64_STD.decode(s).ok())
                    .unwrap_or_default();
                let entry = pending.remove(req_id);
                let mut state = match entry {
                    Some(PendingReply::Unary(tx)) => PendingReply::Chunked {
                        status: msg["status"].as_u64().unwrap_or(200) as u16,
                        headers: msg["headers"].clone(),
                        chunks: HashMap::new(),
                        total,
                        tx,
                    },
                    Some(PendingReply::Chunked { status, headers, chunks, total: t, tx }) => {
                        PendingReply::Chunked { status, headers, chunks, total: t, tx }
                    }
                    _ => return,
                };
                if let PendingReply::Chunked { status, headers, mut chunks, total, tx } = state {
                    chunks.insert(idx, data);
                    if chunks.len() >= total {
                        let mut full = Vec::new();
                        for i in 0..total {
                            if let Some(c) = chunks.get(&i) {
                                full.extend_from_slice(c);
                            }
                        }
                        let _ = tx.send(Ok(json!({
                            "kind": "http.response",
                            "req_id": req_id,
                            "status": status,
                            "headers": headers,
                            "body_b64": BASE64_STD.encode(&full),
                        })));
                    } else {
                        state = PendingReply::Chunked { status, headers, chunks, total, tx };
                        pending.insert(req_id.to_string(), state);
                    }
                }
            }
            "http.stream_start" => {
                if let Some(PendingReply::Stream { meta_tx, .. }) = pending.get_mut(req_id) {
                    let status = msg["status"].as_u64().unwrap_or(200) as u16;
                    let headers = msg["headers"].clone();
                    if let Some(tx) = meta_tx.take() {
                        let _ = tx.send(Ok((status, headers)));
                    }
                }
            }
            "http.stream_chunk" => {
                if let Some(PendingReply::Stream { chunk_tx, .. }) = pending.get(req_id) {
                    if let Some(b64) = msg["data_b64"].as_str() {
                        if let Ok(bytes) = BASE64_STD.decode(b64) {
                            let _ = chunk_tx.send(Some(bytes));
                        }
                    }
                }
            }
            "http.stream_end" => {
                if let Some(PendingReply::Stream { chunk_tx, .. }) = pending.remove(req_id) {
                    let _ = chunk_tx.send(None);
                }
            }
            _ => {}
        }
    }
}

/// In-process local loopback HTTP/SSE proxy (`127.0.0.1:<port>`) tunneling requests over `RelayPeerSession`.
pub struct RelayClientTunnel {
    pub session: Arc<RelayPeerSession>,
    pub local_origin: String,
    pub local_access_token: String,
    server: Arc<Server>,
    stop: Arc<AtomicBool>,
}

impl RelayClientTunnel {
    pub fn start(pairing: ParsedRelayPairing, port: u16) -> Result<Self, String> {
        let session = RelayPeerSession::connect(pairing)?;
        let server = Arc::new(
            Server::http(format!("127.0.0.1:{port}"))
                .map_err(|e| format!("bind local relay proxy: {e}"))?,
        );
        let bound_port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or("missing local relay proxy port")?;
        let local_origin = format!("http://127.0.0.1:{bound_port}");
        let local_access_token = hex::encode(random_bytes::<32>()?);
        let stop = Arc::new(AtomicBool::new(false));

        let srv_ref = Arc::clone(&server);
        let sess_ref = Arc::clone(&session);
        let tok_ref = local_access_token.clone();
        let stop_ref = Arc::clone(&stop);
        let _ = std::thread::Builder::new()
            .name("nola-relay-local-proxy".into())
            .spawn(move || {
                for req in srv_ref.incoming_requests() {
                    if stop_ref.load(Ordering::Acquire) {
                        break;
                    }
                    let sess = Arc::clone(&sess_ref);
                    let expected_tok = tok_ref.clone();
                    let _ = std::thread::spawn(move || {
                        handle_proxy_http(req, &sess, &expected_tok);
                    });
                }
            });

        Ok(Self {
            session,
            local_origin,
            local_access_token,
            server,
            stop,
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.server.unblock();
        self.session.stop();
    }

    pub fn info_json(&self, tunnel_id: &str) -> Value {
        json!({
            "ok": true,
            "tunnel_id": tunnel_id,
            "local_origin": self.local_origin,
            "local_access_token": self.local_access_token,
            "room_id": self.session.pairing.room_id,
            "device_id": self.session.pairing.device_id,
            "active_relay": self.session.active_relay_url(),
        })
    }
}

fn handle_proxy_http(
    mut req: tiny_http::Request,
    session: &RelayPeerSession,
    expected_token: &str,
) {
    // Require local bearer token so unrelated local processes cannot use the tunnel.
    let auth_ok = req.headers().iter().any(|h| {
        h.field.as_str().as_str().eq_ignore_ascii_case("authorization")
            && h.value
                .as_str()
                .trim()
                .strip_prefix("Bearer ")
                .is_some_and(|t| t == expected_token)
    });
    if !auth_ok {
        let _ = req.respond(Response::from_string(r#"{"error":"unauthorized_local_relay_proxy"}"#).with_status_code(StatusCode(401)));
        return;
    }

    let path = req.url().to_string();
    let method = req.method().as_str().to_ascii_uppercase();
    let mut headers = serde_json::Map::new();
    let mut wants_stream = false;
    for h in req.headers() {
        let k = h.field.as_str().as_str().to_ascii_lowercase();
        let v = h.value.as_str().to_string();
        if k == "accept" && v.to_ascii_lowercase().contains("text/event-stream") {
            wants_stream = true;
        }
        if matches!(k.as_str(), "accept" | "accept-language" | "content-type" | "prefer" | "last-event-id") {
            headers.insert(k, Value::String(v));
        }
    }
    let mut body = Vec::new();
    let _ = req.as_reader().take(16 * 1024 * 1024).read_to_end(&mut body);

    let is_approve = path.contains("/approvals/") || path.contains("/questions/");
    let subject = if is_approve {
        format!("nola.r.{}.approve", session.pairing.room_id)
    } else {
        format!("nola.r.{}.cmd", session.pairing.room_id)
    };
    let payload = json!({
        "kind": "http.request",
        "method": method,
        "path": path,
        "headers": headers,
        "body_b64": if body.is_empty() { Value::Null } else { json!(BASE64_STD.encode(&body)) },
        "stream": wants_stream,
    });

    if wants_stream {
        match session.request_stream(subject, payload, Duration::from_secs(30)) {
            Ok((status, hdrs, reader)) => {
                let mut resp_hdrs = Vec::new();
                if let Some(obj) = hdrs.as_object() {
                    for (k, v) in obj {
                        if let (Some(vs), Ok(h)) = (v.as_str(), Header::from_bytes(k.as_bytes(), v.as_str().unwrap_or("").as_bytes())) {
                            let _ = vs;
                            resp_hdrs.push(h);
                        }
                    }
                }
                let resp = Response::new(StatusCode(status), resp_hdrs, reader, None, None);
                let _ = req.respond(resp);
            }
            Err(e) => {
                let _ = req.respond(
                    Response::from_string(json!({"error": "relay_stream_failed", "message": e}).to_string())
                        .with_status_code(StatusCode(502)),
                );
            }
        }
        return;
    }

    match session.request_unary(subject, payload, Duration::from_secs(60)) {
        Ok(val) => {
            let status = val["status"].as_u64().unwrap_or(200) as u16;
            let data = val["body_b64"]
                .as_str()
                .and_then(|s| BASE64_STD.decode(s).ok())
                .unwrap_or_default();
            let mut resp = Response::from_data(data).with_status_code(StatusCode(status));
            if let Some(obj) = val["headers"].as_object() {
                for (k, v) in obj {
                    if let Some(vs) = v.as_str() {
                        if let Ok(h) = Header::from_bytes(k.as_bytes(), vs.as_bytes()) {
                            resp = resp.with_header(h);
                        }
                    }
                }
            }
            let _ = req.respond(resp);
        }
        Err(e) => {
            let _ = req.respond(
                Response::from_string(json!({"error": "relay_request_failed", "message": e}).to_string())
                    .with_status_code(StatusCode(502)),
            );
        }
    }
}
