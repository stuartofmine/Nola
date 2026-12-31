// SPDX-License-Identifier: AGPL-3.0-only
//! Ordered Single-Relay Client & Worker Connector (`r1 -> r2 -> r3`, 3s timeout + 0–500ms jitter +
//! 5-min higher-priority failback probe) + Local Loopback HTTP/SSE Proxy for CLI, iOS, Android & macOS.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use nola_store::Vault;
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};
use tiny_http::{Header, Response, Server, StatusCode};

use x25519_dalek::{x25519, X25519_BASEPOINT_BYTES};
use zeroize::Zeroizing;

use super::crypto::{
    base64url_decode, base64url_encode, build_peer_auth_token, derive_session_key, generate_x25519_keypair,
    open_relay_frame, random_bytes, seal_relay_frame, verify_cap_ticket, RelayEncryptedFrame,
};
use super::nats_ws::{relay_ws_to_http_origin, Gone, NatsEvent, NatsWsClient};
use super::ParsedRelayPairing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_FAILBACK_PROBE_MS: u64 = 5 * 60 * 1000;

struct OutboundFrame {
    subject: String,
    payload: Value,
}

type PendingMap = Arc<Mutex<HashMap<String, PendingReply>>>;

enum ReplySink {
    Unary(mpsc::Sender<Result<Value, String>>),
    Stream {
        meta_tx: Option<mpsc::Sender<Result<(u16, Value), String>>>,
        chunk_tx: mpsc::Sender<Option<Vec<u8>>>,
    },
}

struct PendingReply {
    sink: ReplySink,
    chunks: Option<ReplyChunks>,
    sent: Option<SentFrame>,
}

/// A relay drops what nobody receives, so a request sent while the computer was reconnecting
/// is lost without a word. The same sealed frame can go out again: its sequence number
/// makes the computer carry it out once.
struct SentFrame {
    subject: String,
    wire: Vec<u8>,
    at: Instant,
    repeats: u32,
}

const MAX_REPEATED_FRAME_BYTES: usize = 256 * 1024;

impl PendingReply {
    fn unanswered(&self) -> bool {
        self.chunks.is_none() && !matches!(self.sink, ReplySink::Stream { meta_tx: None, .. })
    }
}

struct ReplyChunks {
    status: u16,
    headers: Value,
    parts: HashMap<usize, Vec<u8>>,
    total: usize,
}

impl ReplySink {
    // Accept: text/event-stream is a preference. A validation error or a
    // regular route still returns an ordinary HTTP response, possibly chunked.
    fn complete(self, msg: Value) {
        match self {
            Self::Unary(tx) => {
                let _ = tx.send(Ok(msg));
            }
            Self::Stream { meta_tx, chunk_tx } => {
                if let Some(tx) = meta_tx {
                    let status = msg["status"].as_u64().unwrap_or(500) as u16;
                    let _ = tx.send(Ok((status, msg["headers"].clone())));
                }
                if let Some(body) = msg["body_b64"].as_str() {
                    if let Ok(bytes) = BASE64_STD.decode(body) {
                        let _ = chunk_tx.send(Some(bytes));
                    }
                }
                let _ = chunk_tx.send(None);
            }
        }
    }
}

// An abandoned request must not keep the connection busy or get replayed
// on reconnection. A stream retains its guard until the HTTP reader closes.
struct PendingRequest {
    id: String,
    pending: PendingMap,
    abort: Option<(mpsc::Sender<OutboundFrame>, String)>,
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        let entry = self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        if entry.is_some() {
            if let Some((tx, subject)) = self.abort.take() {
                let _ = tx.send(OutboundFrame {
                    subject,
                    payload: json!({ "kind": "http.abort", "req_id": self.id }),
                });
            }
        }
    }
}

struct ChunkedBodyReader {
    _request: PendingRequest,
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
                Ok(None) => {
                    self.done = true;
                    return Ok(0);
                }
                Err(_) => {
                    self.done = true;
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "relay stream interrupted"));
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
    pending: PendingMap,
    active_relay_idx: Arc<AtomicUsize>,
    connected: Arc<AtomicBool>,
    force_failover: Arc<AtomicBool>,
    last_reply: Mutex<Instant>,
    tx_seq: Arc<AtomicU64>,
    inbound_dedup: Mutex<super::desktop_bridge::SeqDedupWindow>,
    response_cache: Mutex<super::blocks::Cache>,
    last_snapshot: Arc<Mutex<Option<Value>>>,
    dispatch_notify: Arc<Mutex<Option<mpsc::Sender<Value>>>>,
}

fn default_client_vault() -> Result<Arc<Vault>, String> {
    let path = std::env::var_os("NOLA_VAULT_PATH")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::config::default_vault_path(&crate::config::default_db_path()));
    Vault::open_shared(&path).map_err(|e| e.to_string())
}

// The desktop pins the first authenticated peer. Keep both that identity and
// the native HTTP credential stable across restarts, but generate each one
// independently on this installation. Neither is contained in the invitation.
enum ClientSecret {
    PeerKey,
    LoopbackToken,
}

fn client_secret(
    vault: &Vault,
    pairing: &ParsedRelayPairing,
    purpose: ClientSecret,
) -> Result<Zeroizing<[u8; 32]>, String> {
    const PREFIX: &str = "relay:client_key:v1:";
    let now = now_ms() / 1000;
    let ticket = verify_cap_ticket(&pairing.room_id, &pairing.cap_ticket, now)?;
    if ticket.device_id != pairing.device_id || ticket.role != pairing.role || ticket.epoch != pairing.epoch {
        return Err("relay ticket does not match this client".into());
    }
    let id = sha256_hex(pairing.cap_ticket.as_bytes());
    let suffix = match purpose {
        ClientSecret::PeerKey => "",
        ClientSecret::LoopbackToken => ":loopback",
    };
    let name = format!("{PREFIX}{}:{id}{suffix}", ticket.exp);
    let read = || vault.get_secret(&name).map_err(|e| e.to_string());
    let saved = if let Some(existing) = read()? {
        existing
    } else {
        let keys = vault.list_keys().map_err(|e| e.to_string())?;
        let expired = keys.iter().filter_map(|key| {
            let (expiry, _) = key.strip_prefix(PREFIX)?.split_once(':')?;
            (expiry.parse::<i64>().ok()? <= now).then_some(key.as_str())
        }).collect::<Vec<_>>();
        if !expired.is_empty() {
            vault.delete_secrets(expired).map_err(|e| e.to_string())?;
        }
        let secret = Zeroizing::new(match purpose {
            ClientSecret::PeerKey => generate_x25519_keypair()?.0,
            ClientSecret::LoopbackToken => random_bytes::<32>()?,
        });
        let encoded = Zeroizing::new(base64url_encode(&secret[..]));
        vault.set_secret_if_absent(&name, &encoded).map_err(|e| e.to_string())?;
        read()?.ok_or("relay client identity could not be saved")?
    };
    let encoded = Zeroizing::new(saved);
    let decoded = Zeroizing::new(base64url_decode(&encoded)?);
    let secret = decoded.as_slice().try_into().map_err(|_| "invalid saved relay client identity")?;
    Ok(Zeroizing::new(secret))
}

impl RelayPeerSession {
    pub fn connect(pairing: ParsedRelayPairing) -> Result<Arc<Self>, String> {
        let vault = default_client_vault()?;
        Self::connect_in(pairing, &vault)
    }

    fn connect_in(pairing: ParsedRelayPairing, vault: &Vault) -> Result<Arc<Self>, String> {
        let my_kem_sk = client_secret(vault, &pairing, ClientSecret::PeerKey)?;
        let my_kem_pk = x25519(*my_kem_sk, X25519_BASEPOINT_BYTES);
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
        let force_failover = Arc::new(AtomicBool::new(false));
        // Match Web's time-based sequence space. A restarted process must not
        // replay 1..N into the still-running desktop's deduplication window.
        let first_seq = SystemTime::now().duration_since(UNIX_EPOCH)
            .map_err(|_| "invalid system time")?.as_micros() as u64;
        let tx_seq = Arc::new(AtomicU64::new(first_seq));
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
            force_failover,
            last_reply: Mutex::new(Instant::now()),
            tx_seq,
            inbound_dedup: Mutex::new(super::desktop_bridge::SeqDedupWindow::new()),
            response_cache: Mutex::default(),
            last_snapshot,
            dispatch_notify,
        });

        let initial_timeout = Duration::from_secs(
            (session.pairing.relays.len() as u64 * 6).clamp(15, 28),
        );
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let sess_clone = Arc::clone(&session);
        std::thread::Builder::new()
            .name("nola-relay-peer".into())
            .spawn(move || {
                sess_clone.io_loop(out_rx, Some(ready_tx));
            })
            .map_err(|e| format!("start relay peer: {e}"))?;

        match ready_rx.recv_timeout(initial_timeout) {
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
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn active_relay_url(&self) -> String {
        let idx = self.active_relay_idx.load(Ordering::Acquire);
        self.pairing
            .relays
            .get(idx)
            .cloned()
            .unwrap_or_default()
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

    fn enqueue_request(
        &self,
        subject: String,
        mut payload: Value,
        sink: ReplySink,
    ) -> Result<PendingRequest, String> {
        let id = new_id();
        let obj = payload.as_object_mut().ok_or("invalid relay request")?;
        let room = &self.pairing.room_id;
        let kind = obj.get("kind").and_then(Value::as_str).unwrap_or_default();
        let allowed = match self.pairing.role.as_str() {
            "worker" => kind.starts_with("worker.") && matches!(sink, ReplySink::Unary(_))
                && subject == format!("nola.r.{room}.results.{}", self.pairing.device_id),
            "mobile" => kind == "http.request"
                && (subject == format!("nola.r.{room}.cmd") || subject == format!("nola.r.{room}.approve")),
            _ => false,
        };
        if !allowed {
            return Err("relay request outside paired role".into());
        }
        obj.insert("req_id".into(), json!(id));
        let stream = matches!(sink, ReplySink::Stream { .. });
        if stream {
            obj.insert("stream".into(), json!(true));
        }
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if self.stop.load(Ordering::Acquire) {
                return Err("relay peer session closed".into());
            }
            pending.insert(id.clone(), PendingReply { sink, chunks: None, sent: None });
        }
        let request = PendingRequest {
            id,
            pending: Arc::clone(&self.pending),
            abort: stream.then(|| (self.out_tx.clone(), format!("nola.r.{}.cmd", self.pairing.room_id))),
        };
        self.out_tx
            .send(OutboundFrame { subject, payload })
            .map_err(|_| "relay peer session closed".to_string())?;
        Ok(request)
    }

    /// Executes an E2EE unary RPC (worker or non-streaming HTTP).
    pub fn request_unary(
        &self,
        subject: String,
        payload: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.wait_for_unary(subject, payload, timeout, None)
    }

    /// Abandon a long-running worker RPC when its lease is cancelled. Dropping
    /// PendingRequest removes the correlation ID without replaying the call.
    pub fn request_unary_cancellable(
        &self,
        subject: String,
        payload: Value,
        timeout: Duration,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        self.wait_for_unary(subject, payload, timeout, Some(cancel))
    }

    fn wait_for_unary(
        &self,
        subject: String,
        payload: Value,
        timeout: Duration,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<Value, String> {
        let cancelled = || cancel.is_some_and(|check| check());
        if cancelled() {
            return Err("relay request cancelled".into());
        }
        if timeout.is_zero() {
            return Err("relay request timed out".into());
        }
        let started = Instant::now();
        // A read that a dropped connection cut off is asked once more on the next one.
        // Anything else may have been carried out already.
        let mut again = (payload["method"] == "GET").then(|| (subject.clone(), payload.clone()));
        let (tx, mut rx) = mpsc::channel();
        let mut _request = self.enqueue_request(subject, payload, ReplySink::Unary(tx))?;
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Err("relay request timed out".into());
            }
            let wait = if cancel.is_some() { left.min(Duration::from_millis(200)) } else { left };
            let reply = rx.recv_timeout(wait);
            if cancelled() {
                return Err("relay request cancelled".into());
            }
            match reply {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let (subject, payload) = again.take().ok_or("relay peer session closed")?;
                    let (tx, next) = mpsc::channel();
                    (_request, rx) = (self.enqueue_request(subject, payload, ReplySink::Unary(tx))?, next);
                }
            }
        }
    }

    /// Executes an E2EE streaming HTTP/SSE request over Relay.
    pub fn request_stream(
        &self,
        subject: String,
        payload: Value,
        timeout: Duration,
    ) -> Result<(u16, Value, Box<dyn Read + Send>), String> {
        let (meta_tx, meta_rx) = mpsc::channel();
        let (chunk_tx, chunk_rx) = mpsc::channel();
        let request = self.enqueue_request(subject, payload, ReplySink::Stream {
            meta_tx: Some(meta_tx),
            chunk_tx,
        })?;
        let (status, headers) = meta_rx.recv_timeout(timeout).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => "relay stream start timed out",
            mpsc::RecvTimeoutError::Disconnected => "relay peer session closed",
        })??;
        let reader = ChunkedBodyReader {
            _request: request,
            rx: chunk_rx,
            buf: Vec::new(),
            pos: 0,
            done: false,
        };
        Ok((status, headers, Box::new(reader)))
    }

    fn connect_and_subscribe(
        &self,
        url: &str,
        auth_token: &str,
    ) -> Result<NatsWsClient, String> {
        let mut client = NatsWsClient::connect(
            url,
            auth_token,
            &format!("nola-{}-{}", self.pairing.role, self.pairing.device_id),
            CONNECT_TIMEOUT,
        )?;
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
            return Err("nats subscribe failed".into());
        }
        client.set_read_timeout(Some(Duration::from_millis(30)));
        Ok(client)
    }

    /// Sends an E2EE `mobile.hello` and confirms the Desktop host is actively listening on
    /// this relay before locking onto it. Prevents hanging 50-60s on a relay where the NATS
    /// server is online but Desktop is only connected to a sibling relay.
    fn probe_desktop_on_client(
        &self,
        client: &mut NatsWsClient,
        wait_budget: Duration,
    ) -> Result<bool, String> {
        *self.last_snapshot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let subject = format!("nola.r.{}.cmd", self.pairing.room_id);
        let seq = self.tx_seq.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "kind": "mobile.hello",
            "last_seq": seq,
            "active_conversation_id": Value::Null,
        });
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let frame = seal_relay_frame(
            &self.session_key,
            &self.pairing.room_id,
            &self.pairing.role,
            &self.pairing.device_id,
            Some(self.kem_pk_b64.clone()),
            &subject,
            seq,
            &bytes,
        )?;
        let wire = serde_json::to_vec(&frame).map_err(|e| e.to_string())?;
        client.publish(&subject, &wire)?;

        let deadline = Instant::now() + wait_budget;
        while Instant::now() < deadline {
            if self.stop.load(Ordering::Acquire) {
                return Err("stopped".into());
            }
            match client.poll_event() {
                Ok(Some(NatsEvent::Msg { subject, payload })) => {
                    self.handle_inbound(&subject, &payload);
                    if self
                        .last_snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some()
                    {
                        return Ok(true);
                    }
                }
                Ok(Some(NatsEvent::Pong)) | Ok(None) => {}
                Ok(Some(NatsEvent::Err(e))) => return Err(e),
                Ok(Some(NatsEvent::Closed)) => return Err("relay closed during desktop probe".into()),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    fn connect_ordered(
        &self,
        auth_token: &str,
        start_idx: usize,
    ) -> Result<(usize, NatsWsClient), String> {
        let len = self.pairing.relays.len();
        if len == 0 {
            return Err("no relays configured".into());
        }
        let mut last_err = "no relays configured".to_string();
        let verify_desktop = self.pairing.role == "mobile" && len > 1;
        for offset in 0..len {
            let idx = (start_idx + offset) % len;
            let url = &self.pairing.relays[idx];
            if self.stop.load(Ordering::Acquire) {
                return Err("stopped".into());
            }
            // Small jitter on failover attempts to prevent thundering herd.
            if offset > 0 {
                if let Ok(r) = random_bytes::<2>() {
                    let jitter_ms = u64::from(u16::from_le_bytes(r)) % 250;
                    std::thread::sleep(Duration::from_millis(jitter_ms));
                }
            }
            let mut client = match self.connect_and_subscribe(url, auth_token) {
                Ok(c) => c,
                Err(e) => {
                    last_err = format!("{url}: {e}");
                    continue;
                }
            };
            if verify_desktop {
                match self.probe_desktop_on_client(&mut client, Duration::from_millis(2500)) {
                    Ok(true) => return Ok((idx, client)),
                    Ok(false) => {
                        last_err = format!("desktop host did not respond on {url}");
                        continue;
                    }
                    Err(e) => {
                        last_err = format!("{url}: {e}");
                        continue;
                    }
                }
            }
            return Ok((idx, client));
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
        let mut preferred_start_idx = 0usize;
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
            let (idx, mut client) = match self.connect_ordered(&auth_token, preferred_start_idx) {
                Ok(v) => v,
                Err(e) => {
                    self.connected.store(false, Ordering::Release);
                    if let Some(tx) = initial_ready.take() {
                        let _ = tx.send(Err(e));
                        return;
                    }
                    preferred_start_idx = 0;
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            self.force_failover.store(false, Ordering::Release);
            self.active_relay_idx.store(idx, Ordering::Release);
            self.connected.store(true, Ordering::Release);
            if let Some(tx) = initial_ready.take() {
                let _ = tx.send(Ok(()));
            }

            let (mut last_probe, mut last_repeat) = (Instant::now(), Instant::now());
            let mut prefer_next_relay = false;

            while !self.stop.load(Ordering::Acquire) {
                if self.force_failover.swap(false, Ordering::AcqRel) {
                    prefer_next_relay = true;
                    break;
                }
                let mut write_failed = false;
                while let Ok(out) = out_rx.try_recv() {
                    if self.stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(id) = out.payload.get("req_id").and_then(Value::as_str) {
                        if out.payload["kind"] != "http.abort"
                            && !self.pending.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
                        {
                            continue;
                        }
                    }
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
                    if out.payload["kind"] != "http.abort" && wire.len() <= MAX_REPEATED_FRAME_BYTES {
                        let id = out.payload["req_id"].as_str().unwrap_or_default();
                        if let Some(entry) = self.pending.lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
                            entry.sent = Some(SentFrame { subject: out.subject, wire, at: Instant::now(), repeats: 0 });
                        }
                    }
                }
                if last_repeat.elapsed() >= Duration::from_secs(1) {
                    last_repeat = Instant::now();
                    let to_repeat: Vec<(String, Vec<u8>)> = {
                        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                        let mut batch = Vec::new();
                        for entry in pending.values_mut().filter(|entry| entry.unanswered()) {
                            // After 5, 10, 20 and 40 seconds.
                            let Some(sent) = entry.sent.as_mut().filter(|s| s.repeats < 4 && s.at.elapsed().as_secs() >= 5 << s.repeats) else { continue };
                            sent.repeats += 1;
                            batch.push((sent.subject.clone(), sent.wire.clone()));
                        }
                        batch
                    };
                    for (subject, wire) in to_repeat {
                        write_failed |= client.publish(&subject, &wire).is_err();
                    }
                }
                if write_failed {
                    break;
                }
                if let Err(gone) = client.check_alive() {
                    prefer_next_relay = gone == Gone::Silent;
                    break;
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
                        prefer_next_relay = true;
                        break;
                    }
                }
            }
            if prefer_next_relay && self.pairing.relays.len() > 1 {
                preferred_start_idx = (idx + 1) % self.pairing.relays.len();
            } else {
                preferred_start_idx = 0;
            }
            self.connected.store(false, Ordering::Release);
            // Disconnect/failover invalidates all in-flight unary and streaming requests;
            // drain every pending waiter so callers fail fast and reconcile instead of hanging 60s.
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }

    fn handle_inbound(&self, subject: &str, raw: &[u8]) {
        // Lightweight unencrypted wakeup hint on jobs.dispatch for workers.
        let worker = self.pairing.role == "worker";
        let room = &self.pairing.room_id;
        if worker && subject == format!("nola.r.{room}.jobs.dispatch") {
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
        if frame.role != "desktop" || frame.sender_id != super::desktop_bridge::DESKTOP_DEVICE_ID
            || frame.room_id != *room
            || worker && subject != format!("nola.r.{room}.jobs.{}", self.pairing.device_id)
        {
            return;
        }
        let Ok(plain) = open_relay_frame(&self.session_key, subject, &frame) else {
            return;
        };
        if !self
            .inbound_dedup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .accept(frame.seq)
        {
            return;
        }
        *self.last_reply.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let Ok(msg) = serde_json::from_slice::<Value>(&plain) else {
            return;
        };
        let kind = msg.get("kind").and_then(Value::as_str).unwrap_or("");
        if worker != (kind == "worker.reply") {
            return;
        }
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
                if let Some(entry) = pending.remove(req_id) {
                    drop(pending);
                    entry.sink.complete(msg);
                }
            }
            "http.response_chunk" => {
                let Some(entry) = pending.get_mut(req_id) else { return };
                let idx = msg["chunk_index"].as_u64().unwrap_or(u64::MAX) as usize;
                let total = msg["total_chunks"].as_u64().unwrap_or(0) as usize;
                if idx >= total || total > super::desktop_bridge::MAX_HTTP_CHUNKS {
                    pending.remove(req_id);
                    return;
                }
                let chunks = entry.chunks.get_or_insert_with(|| ReplyChunks {
                    status: msg["status"].as_u64().unwrap_or(200) as u16,
                    headers: Value::Null,
                    parts: HashMap::new(),
                    total,
                });
                if idx == 0 {
                    chunks.headers = msg["headers"].clone();
                }
                let Some(data) = msg["body_b64"].as_str().and_then(|s| BASE64_STD.decode(s).ok()) else {
                    pending.remove(req_id);
                    return;
                };
                if total != chunks.total || data.len() > super::desktop_bridge::MAX_HTTP_CHUNK_BYTES {
                    pending.remove(req_id);
                    return;
                }
                chunks.parts.insert(idx, data);
                if chunks.parts.len() == total {
                    let Some(PendingReply { sink, chunks: Some(chunks), .. }) = pending.remove(req_id) else { return };
                    drop(pending);
                    let mut full = Vec::with_capacity(chunks.parts.values().map(Vec::len).sum());
                    for i in 0..total {
                        full.extend_from_slice(&chunks.parts[&i]);
                    }
                    sink.complete(json!({
                        "kind": "http.response",
                        "req_id": req_id,
                        "status": chunks.status,
                        "headers": chunks.headers,
                        "body_b64": BASE64_STD.encode(&full),
                    }));
                }
            }
            "http.stream_start" => {
                if let Some(ReplySink::Stream { meta_tx, .. }) = pending.get_mut(req_id).map(|entry| &mut entry.sink) {
                    let status = msg["status"].as_u64().unwrap_or(200) as u16;
                    let headers = msg["headers"].clone();
                    if let Some(tx) = meta_tx.take() {
                        let _ = tx.send(Ok((status, headers)));
                    }
                }
            }
            "http.stream_chunk" => {
                if let Some(ReplySink::Stream { chunk_tx, .. }) = pending.get(req_id).map(|entry| &entry.sink) {
                    if let Some(b64) = msg["data_b64"].as_str() {
                        if let Ok(bytes) = BASE64_STD.decode(b64) {
                            let _ = chunk_tx.send(Some(bytes));
                        }
                    }
                }
            }
            "http.stream_end" => {
                if let Some(ReplySink::Stream { chunk_tx, .. }) = pending.remove(req_id).map(|entry| entry.sink) {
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
        let vault = default_client_vault()?;
        Self::start_in(pairing, port, &vault)
    }

    pub(crate) fn start_in(pairing: ParsedRelayPairing, port: u16, vault: &Vault) -> Result<Self, String> {
        if pairing.role != "mobile" || pairing.worker_token.is_some() {
            return Err("mobile pairing required".into());
        }
        let token = client_secret(vault, &pairing, ClientSecret::LoopbackToken)?;
        let local_access_token = hex::encode(&token[..]);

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
        let session = RelayPeerSession::connect_in(pairing, vault)?;
        let stop = Arc::new(AtomicBool::new(false));
        let nonces = Arc::new(Mutex::new(crate::web_server::auth::BoundedNonceCache::default()));

        let srv_ref = Arc::clone(&server);
        let sess_ref = Arc::clone(&session);
        let tok_ref = local_access_token.clone();
        let stop_ref = Arc::clone(&stop);
        let nonces_ref = Arc::clone(&nonces);
        std::thread::Builder::new()
            .name("nola-relay-local-proxy".into())
            .spawn(move || {
                for req in srv_ref.incoming_requests() {
                    if stop_ref.load(Ordering::Acquire) {
                        break;
                    }
                    let sess = Arc::clone(&sess_ref);
                    let expected_tok = tok_ref.clone();
                    let nonces_clone = Arc::clone(&nonces_ref);
                    let _ = std::thread::spawn(move || {
                        handle_proxy_http(req, &sess, &expected_tok, &nonces_clone);
                    });
                }
            })
            .map_err(|e| {
                session.stop();
                format!("start local relay proxy: {e}")
            })?;

        Ok(Self {
            session,
            local_origin,
            local_access_token,
            server,
            stop,
        })
    }

    pub fn is_alive(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && self.session.is_connected()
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
            "logical_origin": format!("http://relay-{}.localhost", self.session.pairing.room_id.to_ascii_lowercase()),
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
    nonces: &Arc<Mutex<crate::web_server::auth::BoundedNonceCache>>,
) {
    let path = req.url().to_string();
    let method = req.method().as_str().to_ascii_uppercase();
    let mut body = Vec::new();
    let _ = req.as_reader().take(64 * 1024 * 1024).read_to_end(&mut body);

    // Require local bearer token OR mobile HMAC proof so unrelated local processes cannot use the tunnel.
    let bearer_ok = req.headers().iter().any(|h| {
        h.field.as_str().as_str().eq_ignore_ascii_case("authorization")
            && h.value
                .as_str()
                .trim()
                .strip_prefix("Bearer ")
                .is_some_and(|t| crate::web_server::auth::ct_eq(t.trim(), expected_token))
    });
    let hmac_result = if bearer_ok {
        crate::web_server::auth::MobileHmacResult::NotPresent
    } else {
        crate::web_server::auth::validate_mobile_hmac_auth(
            &req,
            &method,
            &path,
            &body,
            expected_token,
            nonces,
        )
    };
    if !bearer_ok && hmac_result != crate::web_server::auth::MobileHmacResult::Valid {
        let code = if hmac_result == crate::web_server::auth::MobileHmacResult::ReplayedNonce {
            r#"{"error":"replayed_mobile_nonce"}"#
        } else {
            r#"{"error":"unauthorized_local_relay_proxy"}"#
        };
        let _ = req.respond(Response::from_string(code).with_status_code(StatusCode(401)));
        return;
    }
    if super::desktop_bridge::is_worker_http_path(&path) {
        let _ = req.respond(Response::from_string(r#"{"error":"worker_token_scope_denied"}"#)
            .with_status_code(StatusCode(403)));
        return;
    }

    let has_mobile_crypto = crate::web_server::auth::header_value(&req, "x-nola-mobile-crypto")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("aes-gcm-v1"));
    if has_mobile_crypto && !body.is_empty() {
        match crate::web_server::auth::maybe_decrypt_mobile_body(&body, expected_token) {
            Ok(val) => {
                if let Ok(plain) = serde_json::to_vec(&val) {
                    body = plain;
                }
            }
            Err(e) => {
                let _ = req.respond(
                    Response::from_string(json!({"error": "invalid_mobile_crypto_body", "message": e}).to_string())
                        .with_status_code(StatusCode(400)),
                );
                return;
            }
        }
    }

    let mut headers = serde_json::Map::new();
    let mut wants_stream = false;
    for h in req.headers() {
        let k = h.field.as_str().as_str().to_ascii_lowercase();
        let v = h.value.as_str().to_string();
        if k == "accept" && v.to_ascii_lowercase().contains("text/event-stream") {
            wants_stream = true;
        }
        if matches!(
            k.as_str(),
            "accept"
                | "accept-language"
                | "content-type"
                | "prefer"
                | "range"
                | "if-range"
                | "last-event-id"
                | "x-nola-handoff-key"
                | "x-nola-client-platform"
                | "x-nola-mobile-client"
        ) {
            headers.insert(k, Value::String(v));
        }
    }

    let is_approve = super::desktop_bridge::is_approve_http_path(&path);
    let subject = if is_approve {
        format!("nola.r.{}.approve", session.pairing.room_id)
    } else {
        format!("nola.r.{}.cmd", session.pairing.room_id)
    };
    let cacheable = !wants_stream && path.len() <= 2048 && super::blocks::eligible(&path)
        && (method == "GET" || (method == "POST" && body.len() <= 2048
            && serde_json::from_slice::<Value>(&body).ok().is_some_and(|v| v["operation"] == "history")));
    let base = cacheable.then(|| session.response_cache.lock().unwrap_or_else(|e| e.into_inner()).get(&path)).flatten();
    let mut payload = json!({
        "kind": "http.request",
        "method": method,
        "path": path,
        "headers": headers,
        "body_b64": if body.is_empty() { Value::Null } else { json!(BASE64_STD.encode(&body)) },
        "stream": wants_stream,
    });

    if let Some(previous) = &base {
        payload["blocks_v1"] = json!(previous.tags());
    }
    let crypto_token = has_mobile_crypto.then_some(expected_token);
    if wants_stream {
        match session.request_stream(subject, payload, Duration::from_secs(30)) {
            Ok((status, headers, mut reader)) => {
                let is_sse = headers["content-type"]
                    .as_str()
                    .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
                if !is_sse {
                    let mut body = Vec::new();
                    if reader.read_to_end(&mut body).is_err() {
                        let _ = req.respond(Response::empty(StatusCode(502)));
                        return;
                    }
                    respond_regular(req, status, &headers, body, crypto_token);
                    return;
                }
                let mut response_headers = proxy_headers(&headers, true);
                if let Some(token) = crypto_token {
                    response_headers.push(mobile_crypto_header());
                    reader = Box::new(MobileCryptoSseReader::new(reader, token.to_owned()));
                }
                let _ = req.respond(Response::new(StatusCode(status), response_headers, reader, None, None));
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

    let asked_at = Instant::now();
    match session.request_unary(subject, payload, Duration::from_secs(60)) {
        Ok(val) => {
            let status = val["status"].as_u64().unwrap_or(200) as u16;
            let data = val["body_b64"]
                .as_str()
                .and_then(|s| BASE64_STD.decode(s).ok())
                .unwrap_or_default();
            let data = if let Some(patch) = val.get("blocks_v1") {
                let Some(full) = base.and_then(|prev| prev.restore(patch, &data)) else {
                    session.response_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(path, &[]);
                    let _ = req.respond(Response::empty(StatusCode(502)));
                    return;
                };
                full
            } else { data };
            if cacheable && status == 200 {
                session.response_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(path, &data);
            }
            respond_regular(req, status, &val["headers"], data, crypto_token);
        }
        Err(e) => {
            // One slow answer is no reason to break off every other request on this relay.
            let silent = *session.last_reply.lock().unwrap_or_else(|e| e.into_inner()) < asked_at;
            if silent && e.contains("timed out") && session.pairing.relays.len() > 1 {
                session.force_failover.store(true, Ordering::Release);
            }
            let _ = req.respond(
                Response::from_string(json!({"error": "relay_request_failed", "message": e}).to_string())
                    .with_status_code(StatusCode(502)),
            );
        }
    }
}

fn mobile_crypto_header() -> Header {
    Header::from_bytes(&b"X-Nola-Mobile-Crypto"[..], &b"aes-gcm-v1"[..]).expect("static header")
}

fn proxy_headers(headers: &Value, omit_length: bool) -> Vec<Header> {
    headers.as_object().into_iter().flatten().filter_map(|(key, value)| {
        if omit_length && key.eq_ignore_ascii_case("content-length") {
            return None;
        }
        Header::from_bytes(key.as_bytes(), value.as_str()?.as_bytes()).ok()
    }).collect()
}

fn respond_regular(
    req: tiny_http::Request,
    status: u16,
    headers: &Value,
    mut data: Vec<u8>,
    crypto_token: Option<&str>,
) {
    let mut wrapped = false;
    if let Some(token) = crypto_token {
        if let Ok(parsed) = serde_json::from_slice::<Value>(&data) {
            if parsed.get("type").and_then(Value::as_str) != Some("encrypted") {
                let Ok(bytes) = crate::web_server::auth::maybe_encrypt_api_payload(&parsed, Some(token))
                    .and_then(|enc| serde_json::to_vec(&enc).map_err(|e| e.to_string()))
                else {
                    let _ = req.respond(Response::empty(StatusCode(502)));
                    return;
                };
                data = bytes;
                wrapped = true;
            }
        }
    }
    let mut response = Response::from_data(data).with_status_code(StatusCode(status));
    for header in proxy_headers(headers, wrapped) {
        response.add_header(header);
    }
    if wrapped {
        response.add_header(mobile_crypto_header());
    }
    let _ = req.respond(response);
}

struct MobileCryptoSseReader {
    inner: io::BufReader<Box<dyn Read + Send>>,
    token: String,
    out_buf: Vec<u8>,
    out_pos: usize,
    done: bool,
}

impl MobileCryptoSseReader {
    fn new(reader: Box<dyn Read + Send>, token: String) -> Self {
        Self {
            inner: io::BufReader::new(reader),
            token,
            out_buf: Vec::new(),
            out_pos: 0,
            done: false,
        }
    }
}

impl Read for MobileCryptoSseReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        use std::io::BufRead as _;
        if self.done {
            return Ok(0);
        }
        while self.out_pos >= self.out_buf.len() {
            let mut line = String::new();
            let n = self.inner.read_line(&mut line)?;
            if n == 0 {
                self.done = true;
                return Ok(0);
            }
            self.out_buf.clear();
            self.out_pos = 0;
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if let Some(rest) = trimmed.strip_prefix("data:") {
                let payload = rest.trim();
                if !payload.is_empty() && payload != "[DONE]" {
                    if let Ok(val) = serde_json::from_str::<Value>(payload) {
                        if val.get("type").and_then(Value::as_str) != Some("encrypted") {
                            let encoded = crate::web_server::auth::encode_sse_frame(
                                &val,
                                Some(&self.token),
                            );
                            // Strip trailing double newline if the upstream stream already emits blank separator lines.
                            let slice = encoded.strip_suffix(b"\n\n").unwrap_or(&encoded);
                            self.out_buf.extend_from_slice(slice);
                            self.out_buf.push(b'\n');
                            continue;
                        }
                    }
                }
            }
            self.out_buf.extend_from_slice(line.as_bytes());
        }
        let avail = &self.out_buf[self.out_pos..];
        let n = avail.len().min(out.len());
        out[..n].copy_from_slice(&avail[..n]);
        self.out_pos += n;
        Ok(n)
    }
}
