// SPDX-License-Identifier: AGPL-3.0-only
//! Multi-Homed Desktop Relay Bridge (RFC-002 Section 3.1, 3.2, 3.3, 4.1 & 4.2).
//!
//! Maintains concurrent lightweight idle WebSocket connections to all configured relays
//! (`r1`, `r2`, `r3`), eliminates split-brain under asymmetric network loss, deduplicates
//! by `(sender_device_id, seq)`, routes replies back over each peer's active relay,
//! batches SSE stream deltas over 150–200ms windows, and orchestrates 2-phase `AllowClient`
//! `nola-tailcat` bundle streaming with lazy encrypted HTTP Blob fallback.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use nola_store::Store;
use nola_types::{now_ms, sha256_hex};
use serde_json::{json, Value};

use crate::verify_runtime;
use crate::verify_runtime::worker_protocol::{dispatch_job_rpc, str_vec, worker_heartbeat, JobEndpoint};

use super::crypto::{
    base64url_decode, build_desktop_blob_auth_token, build_desktop_nats_auth_token,
    derive_blob_key, derive_session_key, open_relay_frame, random_bytes, seal_blob_bytes,
    seal_relay_frame, RelayDesktopIdentity, RelayEncryptedFrame,
};
use super::nats_ws::{relay_ws_to_http_origin, NatsEvent, NatsWsClient};
use super::{
    change_devices, load_or_create_desktop_identity, load_paired_devices, load_relay_config,
    record_daily_relay_traffic, relay_traffic_json,
};

pub(super) const DESKTOP_DEVICE_ID: &str = "desktop";
const SSE_BATCH_WINDOW: Duration = Duration::from_millis(180);
const MAX_HTTP_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_HTTP_CHUNK_BYTES: usize = 512 * 1024;
pub(super) const MAX_HTTP_CHUNKS: usize = MAX_HTTP_RESPONSE_BYTES.div_ceil(MAX_HTTP_CHUNK_BYTES);
const RECENT_LOG_RING_SIZE: usize = 20;
const LAST_SEEN_GAP_MS: i64 = 60_000;
const MAX_CONCURRENT_RELAY_DISPATCH: usize = 64;
const BUNDLE_HELPER_READY_TIMEOUT: Duration = Duration::from_secs(15);

// The managed host may surface these fixed fields without enabling raw stderr.
// Only log authenticated probes, never the URL, invitation, peer or error text.
fn log_mobile_probe(node: usize, phase: &'static str, result: &str, start: Instant) {
    if std::env::var_os("NOLA_RELAY_DIAGNOSTICS").as_deref() == Some("1".as_ref()) {
        let _ = writeln!(
            std::io::stderr(),
            "nola-relay {phase} node={} result={result} elapsed_ms={}",
            node + 1,
            start.elapsed().as_millis()
        );
    }
}

pub(super) fn is_worker_http_path(path: &str) -> bool {
    super::api_route(path).is_some_and(|p| p.starts_with("workers/"))
}

pub(super) fn is_approve_http_path(path: &str) -> bool {
    let raw = path.split('?').next().unwrap_or(path);
    let Some(p) = super::api_route(raw) else { return false };
    p == "chat/agent/v2/device-tool"
        || (p.starts_with("chat/conversations/")
            && (p.ends_with("/permission")
                || p.ends_with("/user-input")
                || p.ends_with("/device-tool")
                || p.contains("/approvals/")
                || p.contains("/questions/")))
}

struct DispatchSlotGuard(Arc<AtomicUsize>);

impl Drop for DispatchSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_dispatch_slot(counter: &Arc<AtomicUsize>) -> Option<DispatchSlotGuard> {
    let mut cur = counter.load(Ordering::Acquire);
    while cur < MAX_CONCURRENT_RELAY_DISPATCH {
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(DispatchSlotGuard(Arc::clone(counter))),
            Err(next) => cur = next,
        }
    }
    None
}

fn initial_monotonic_seq() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(1)
        .max(1)
}

enum RelaySender {
    Mobile,
    Worker(verify_runtime::VerifyWorkerTokenRecord),
}

#[derive(Clone)]
pub struct DesktopRelayHostContext {
    pub store: Store,
    pub host_id: String,
    pub web_port: u16,
    pub access_token: String,
    pub tailcat_helper: Option<PathBuf>,
    pub tailcat_helper_sha256: Option<String>,
}

#[derive(Debug, Clone)]
struct RelayConnHealth {
    url: String,
    connected: bool,
    last_error: Option<String>,
    connected_since_ms: Option<i64>,
    last_pong_ms: Option<i64>,
}

#[derive(Clone)]
struct OutboundNatsMsg {
    subject: String,
    payload: Vec<u8>,
}

pub(super) struct SeqDedupWindow {
    highest: u64,
    seen: VecDeque<u64>,
}

impl SeqDedupWindow {
    pub(super) fn new() -> Self {
        Self {
            highest: 0,
            seen: VecDeque::with_capacity(256),
        }
    }

    pub(super) fn accept(&mut self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        if self.seen.contains(&seq) {
            return false;
        }
        if self.highest > 256 && seq <= self.highest - 256 {
            return false;
        }
        if seq > self.highest {
            self.highest = seq;
        }
        if self.seen.len() >= 256 {
            self.seen.pop_front();
        }
        self.seen.push_back(seq);
        true
    }
}

// A single authenticated, read-only hello may arrive over several relays.
// Keep only its sealed, data-free ACK for the duration of the race. Duplicate
// deliveries never dispatch an operation or change the return path.
struct PathAck {
    request: u64,
    nonce: String,
    created: Instant,
    sent: u32,
    reply: OutboundNatsMsg,
}

struct PeerSessionState {
    path_ack: Option<PathAck>,
    session_key: [u8; 32],
    last_relay_idx: usize,
    dedup: SeqDedupWindow,
    tx_seq: u64,
    recent_events: VecDeque<Value>,
}

struct ActiveBundleHost {
    child: Child,
    started_at: Instant,
}

impl Drop for ActiveBundleHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct BridgeGeneration {
    stop: Arc<AtomicBool>,
    senders: Vec<mpsc::Sender<OutboundNatsMsg>>,
    relays: Vec<String>,
    health: Arc<Mutex<Vec<RelayConnHealth>>>,
    identity: RelayDesktopIdentity,
}

pub struct DesktopRelayBridge {
    ctx: DesktopRelayHostContext,
    generation: Mutex<Option<Arc<BridgeGeneration>>>,
    peers: Arc<Mutex<HashMap<String, PeerSessionState>>>,
    last_seen: Mutex<HashMap<String, i64>>,
    reconciling: Mutex<()>,
    active_streams: Arc<Mutex<HashMap<(String, String), Arc<AtomicBool>>>>,
    active_bundle_hosts: Arc<Mutex<HashMap<String, ActiveBundleHost>>>,
    in_flight_dispatches: Arc<AtomicUsize>,
    dispatch_seq: AtomicU64,
    session_tx_bytes: AtomicU64,
    session_rx_bytes: AtomicU64,
    pending_tx_bytes: AtomicU64,
    pending_rx_bytes: AtomicU64,
    last_traffic_flush_ms: AtomicU64,
}

impl DesktopRelayBridge {
    pub fn new(ctx: DesktopRelayHostContext) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            generation: Mutex::new(None),
            peers: Arc::new(Mutex::new(HashMap::new())),
            last_seen: Mutex::default(),
            reconciling: Mutex::new(()),
            active_streams: Arc::new(Mutex::new(HashMap::new())),
            active_bundle_hosts: Arc::new(Mutex::new(HashMap::new())),
            in_flight_dispatches: Arc::new(AtomicUsize::new(0)),
            dispatch_seq: AtomicU64::new(1),
            session_tx_bytes: AtomicU64::new(0),
            session_rx_bytes: AtomicU64::new(0),
            pending_tx_bytes: AtomicU64::new(0),
            pending_rx_bytes: AtomicU64::new(0),
            last_traffic_flush_ms: AtomicU64::new(now_ms().max(0) as u64),
        })
    }

    fn record_tx_bytes(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.session_tx_bytes.fetch_add(bytes, Ordering::Relaxed);
        let pending = self.pending_tx_bytes.fetch_add(bytes, Ordering::Relaxed).saturating_add(bytes);
        self.maybe_flush_traffic(pending);
    }

    fn record_rx_bytes(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.session_rx_bytes.fetch_add(bytes, Ordering::Relaxed);
        let pending = self.pending_rx_bytes.fetch_add(bytes, Ordering::Relaxed).saturating_add(bytes);
        self.maybe_flush_traffic(pending);
    }

    fn maybe_flush_traffic(&self, recent_pending: u64) {
        let now = now_ms().max(0) as u64;
        let last = self.last_traffic_flush_ms.load(Ordering::Relaxed);
        if recent_pending >= 65_536 || now.saturating_sub(last) >= 10_000 {
            if self
                .last_traffic_flush_ms
                .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                self.flush_traffic_to_store();
            }
        }
    }

    fn flush_traffic_to_store(&self) -> super::RelayDailyTraffic {
        let tx = self.pending_tx_bytes.swap(0, Ordering::AcqRel);
        let rx = self.pending_rx_bytes.swap(0, Ordering::AcqRel);
        record_daily_relay_traffic(&self.ctx.store, tx, rx)
    }

    pub fn live_traffic_json(&self) -> Value {
        let daily = self.flush_traffic_to_store();
        relay_traffic_json(
            &daily,
            self.session_tx_bytes.load(Ordering::Relaxed),
            self.session_rx_bytes.load(Ordering::Relaxed),
        )
    }

    /// Relay settings and pairings also change in a terminal and in other programs of this computer.
    pub(crate) fn follow_store(self: &Arc<Self>, closing: Arc<AtomicBool>) {
        let bridge = Arc::clone(self);
        crate::change_feed::on_change("nola-relay-follow", &self.ctx.store, nola_types::ChangeTopic::Devices, move || closing.load(Ordering::Acquire), move || {
            let _ = bridge.reconcile();
            let devices = load_paired_devices(&bridge.ctx.store);
            let gone: Vec<String> = bridge.peers.lock().unwrap_or_else(|e| e.into_inner()).keys()
                .filter(|id| devices.get(*id).is_none_or(|device| device.revoked)).cloned().collect();
            for id in gone { bridge.invalidate_device(Some(&id)); }
        });
        let _ = self.reconcile();
    }

    /// Reconciles live background multi-homed relay connections with persisted `RelayConfig`.
    pub fn reconcile(self: &Arc<Self>) -> Result<(), String> {
        let _turn = self.reconciling.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = load_relay_config(&self.ctx.store);
        let identity = load_or_create_desktop_identity(&self.ctx.store)?;
        // New invitations are read from the store as messages arrive. Do not
        // cancel existing mobile streams or worker downloads to add a device.
        if cfg.enabled && self.generation.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().is_some_and(|current| {
                current.identity.room_id == identity.room_id
                    && current.identity.epoch == identity.epoch
                    && current.relays == cfg.relays
                    && !current.stop.load(Ordering::Acquire)
            })
        {
            return Ok(());
        }
        self.stop_current_generation();
        if !cfg.enabled || cfg.relays.is_empty() {
            return Ok(());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let health = Arc::new(Mutex::new(
            cfg.relays
                .iter()
                .map(|url| RelayConnHealth {
                    url: url.clone(),
                    connected: false,
                    last_error: None,
                    connected_since_ms: None,
                    last_pong_ms: None,
                })
                .collect::<Vec<_>>(),
        ));
        let mut senders = Vec::with_capacity(cfg.relays.len());
        let mut receivers = Vec::with_capacity(cfg.relays.len());
        for _ in &cfg.relays {
            let (tx, rx) = mpsc::channel::<OutboundNatsMsg>();
            senders.push(tx);
            receivers.push(rx);
        }
        let gen = Arc::new(BridgeGeneration {
            stop: Arc::clone(&stop),
            senders,
            relays: cfg.relays.clone(),
            health: Arc::clone(&health),
            identity: identity.clone(),
        });
        *self.generation.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&gen));

        for (idx, (relay_url, rx)) in cfg.relays.into_iter().zip(receivers.into_iter()).enumerate() {
            let bridge = Arc::clone(self);
            let gen_ref = Arc::clone(&gen);
            let _ = std::thread::Builder::new()
                .name(format!("nola-relay-r{}", idx + 1))
                .spawn(move || {
                    bridge.run_relay_worker(idx, relay_url, rx, gen_ref);
                });
        }
        Ok(())
    }

    pub fn stop_current_generation(&self) {
        let _ = self.flush_traffic_to_store();
        if let Some(prev) = self.generation.lock().unwrap_or_else(|e| e.into_inner()).take() {
            prev.stop.store(true, Ordering::SeqCst);
        }
        for (_, cancel) in self
            .active_streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            cancel.store(true, Ordering::SeqCst);
        }
        self.active_bundle_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn invalidate_device(&self, device_id: Option<&str>) {
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = device_id {
            peers.remove(id);
        } else {
            peers.clear();
        }
        drop(peers);
        self.active_streams.lock().unwrap_or_else(|e| e.into_inner()).retain(|(peer, _), flag| {
            let keep = device_id.is_some_and(|id| id != peer);
            if !keep {
                flag.store(true, Ordering::Release);
            }
            keep
        });
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.generation.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            .is_some_and(|g| g.health.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|h| h.connected))
    }

    pub fn live_health_json(&self) -> Vec<Value> {
        let guard = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gen) = guard.as_ref() else {
            return Vec::new();
        };
        let out = gen
            .health
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .enumerate()
            .map(|(i, h)| {
                json!({
                    "id": format!("r{}", i + 1),
                    "url": h.url,
                    "connected": h.connected,
                    "last_error": h.last_error,
                    "connected_since_ms": h.connected_since_ms,
                    "last_pong_ms": h.last_pong_ms,
                })
            })
            .collect();
        out
    }

    /// Broadcasts a lightweight wakeup hint on `nola.r.{room_id}.jobs.dispatch` across all connected relays.
    pub fn notify_verify_dispatch(&self, run_id: &str, epoch: u32) {
        let guard = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gen) = guard.as_ref() else { return };
        let subject = format!("nola.r.{}.jobs.dispatch", gen.identity.room_id);
        let seq = self.dispatch_seq.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "proto": 1,
            "kind": "jobs.dispatch",
            "run_id": run_id,
            "epoch": epoch,
            "seq": seq,
        });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            for tx in &gen.senders {
                let _ = tx.send(OutboundNatsMsg {
                    subject: subject.clone(),
                    payload: bytes.clone(),
                });
            }
        }
    }

    fn run_relay_worker(
        self: &Arc<Self>,
        idx: usize,
        relay_url: String,
        rx: mpsc::Receiver<OutboundNatsMsg>,
        gen: Arc<BridgeGeneration>,
    ) {
        let mut backoff_ms = 500u64;
        // Taken from the queue when the connection broke. It goes out first on the next one.
        let mut unsent: Option<OutboundNatsMsg> = None;
        while !gen.stop.load(Ordering::Acquire) {
            let auth_token = match build_desktop_nats_auth_token(&gen.identity, DESKTOP_DEVICE_ID) {
                Ok(t) => t,
                Err(e) => {
                    self.set_health(&gen, idx, false, Some(e));
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            match NatsWsClient::connect(
                &relay_url,
                &auth_token,
                &format!("nola-desktop-r{}", idx + 1),
                Duration::from_secs(5),
            ) {
                Ok(mut client) => {
                    backoff_ms = 500;
                    let room = &gen.identity.room_id;
                    let sub_ok = client.subscribe(&format!("nola.r.{room}.cmd")).is_ok()
                        && client.subscribe(&format!("nola.r.{room}.approve")).is_ok()
                        && client.subscribe(&format!("nola.r.{room}.results.>")).is_ok();
                    if !sub_ok {
                        self.set_health(&gen, idx, false, Some("nats subscribe failed".into()));
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                    client.set_read_timeout(Some(Duration::from_millis(30)));
                    self.set_health(&gen, idx, true, None);

                    while !gen.stop.load(Ordering::Acquire) {
                        // Drain all pending outbound frames immediately with 0ms delay.
                        let mut write_err = None;
                        while let Some(out) = unsent.take().or_else(|| rx.try_recv().ok()) {
                            let bytes = out.payload.len() as u64;
                            if let Err(e) = client.publish(&out.subject, &out.payload) {
                                (write_err, unsent) = (Some(e), Some(out));
                                break;
                            }
                            self.record_tx_bytes(bytes);
                        }
                        if let Some(e) = write_err {
                            self.set_health(&gen, idx, false, Some(e));
                            break;
                        }
                        if let Err(gone) = client.check_alive() {
                            self.set_health(&gen, idx, false, Some(gone.to_string()));
                            break;
                        }
                        match client.poll_event() {
                            Ok(Some(NatsEvent::Msg { subject, payload })) => {
                                self.handle_inbound_msg(idx, &gen, &subject, &payload);
                            }
                            Ok(Some(NatsEvent::Pong)) => {
                                if let Ok(mut h) = gen.health.lock() {
                                    if let Some(slot) = h.get_mut(idx) {
                                        slot.last_pong_ms = Some(now_ms());
                                    }
                                }
                            }
                            Ok(Some(NatsEvent::Err(e))) => {
                                self.set_health(&gen, idx, false, Some(e));
                                break;
                            }
                            Ok(Some(NatsEvent::Closed)) => {
                                self.set_health(&gen, idx, false, Some("closed".into()));
                                break;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                self.set_health(&gen, idx, false, Some(e));
                                break;
                            }
                        }
                    }
                }
                Err(e) => {
                    self.set_health(&gen, idx, false, Some(e));
                }
            }
            if gen.stop.load(Ordering::Acquire) {
                break;
            }
            let sleep_until = Instant::now() + Duration::from_millis(backoff_ms);
            while Instant::now() < sleep_until && !gen.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(100));
            }
            backoff_ms = (backoff_ms * 2).min(15_000);
        }
        self.set_health(&gen, idx, false, None);
    }

    fn set_health(&self, gen: &BridgeGeneration, idx: usize, connected: bool, err: Option<String>) {
        if let Ok(mut guard) = gen.health.lock() {
            if let Some(slot) = guard.get_mut(idx) {
                slot.connected = connected;
                slot.last_error = err;
                if connected {
                    slot.connected_since_ms = Some(now_ms());
                }
            }
        }
    }

    fn desktop_reply(
        gen: &BridgeGeneration,
        session_key: [u8; 32],
        subject: &str,
        seq: u64,
        payload: &Value,
    ) -> Result<OutboundNatsMsg, String> {
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let frame = seal_relay_frame(
            &session_key,
            &gen.identity.room_id,
            "desktop",
            DESKTOP_DEVICE_ID,
            None,
            subject,
            seq,
            &bytes,
        )?;
        let wire = serde_json::to_vec(&frame).map_err(|e| e.to_string())?;
        Ok(OutboundNatsMsg { subject: subject.to_owned(), payload: wire })
    }

    fn resolve_and_open_frame(
        &self,
        relay_idx: usize,
        gen: &BridgeGeneration,
        subject: &str,
        frame: &RelayEncryptedFrame,
    ) -> Result<Option<(String, RelaySender, [u8; 32], Value)>, String> {
        if frame.room_id != gen.identity.room_id {
            return Err("room_id mismatch".into());
        }
        let sender_id = frame.sender_id.clone();
        let devices = load_paired_devices(&self.ctx.store);
        let Some(dev) = devices.get(&sender_id) else {
            return Err(format!("unknown paired device '{sender_id}'"));
        };
        if dev.revoked || dev.epoch != gen.identity.epoch || dev.role != frame.role {
            return Err("device revoked, epoch mismatch, or role mismatch".into());
        }
        if dev.exp_sec <= now_ms() / 1000 {
            return Err("device pairing expired".into());
        }

        // Only reuse an authenticated session for a pinned peer. A failed
        // first scan must not occupy the slot or change the return route.
        let peer_pk_b64 = frame.kem_pk.as_deref().or(dev.peer_kem_pk_b64.as_deref())
            .ok_or_else(|| "missing peer kem_pk".to_string())?;
        let cached_key = if let Some(pinned) = dev.peer_kem_pk_b64.as_deref() {
            if pinned != peer_pk_b64 {
                return Err("peer_kem_pk mismatch against persisted key".into());
            }
            self.peers.lock().unwrap_or_else(|e| e.into_inner())
                .get(&sender_id).map(|peer| peer.session_key)
        } else {
            None
        };
        let session_key = if let Some(key) = cached_key {
            key
        } else {
            let peer_pk: [u8; 32] = base64url_decode(peer_pk_b64)?
                .try_into()
                .map_err(|_| "invalid peer_kem_pk length".to_string())?;
            let pair_psk: [u8; 32] = base64url_decode(&dev.pair_psk_b64)?
                .try_into()
                .map_err(|_| "invalid pair_psk length".to_string())?;
            let my_kem_sk = gen.identity.kem_secret_key()?;
            let sign_pk = gen.identity.sign_public_key()?;
            derive_session_key(&my_kem_sk, &peer_pk, &pair_psk, &sign_pk)?
        };

        let plaintext = open_relay_frame(&session_key, subject, frame)?;
        let payload: Value =
            serde_json::from_slice(&plaintext).map_err(|e| format!("invalid decrypted json: {e}"))?;
        // Pairing and worker credentials are a single grant. Never let a relay
        // peer use another node's token or a LAN token to bypass its TLS proof.
        let room = &gen.identity.room_id;
        let sender = match dev.role.as_str() {
            "mobile" if subject == format!("nola.r.{room}.cmd")
                || subject == format!("nola.r.{room}.approve") => RelaySender::Mobile,
            "worker" if subject == format!("nola.r.{room}.results.{sender_id}") => {
                let worker = payload["worker_token"].as_str()
                    .and_then(|token| verify_runtime::authenticate_worker_token(&self.ctx.store, token))
                    .filter(|worker| dev.worker_token_id.as_ref() == Some(&worker.token_id)
                        && dev.worker_node_id.as_ref() == Some(&worker.node_id))
                    .ok_or_else(|| "invalid_worker_token".to_owned())?;
                // Older relay invitations recorded host as None. Never pin a peer
                // that tries to switch sources or reuse a delegated credential.
                let paired_source = worker.secure_source.as_deref().unwrap_or("host");
                if !matches!(paired_source, "host" | "worker")
                    || payload.get("model_source").is_some_and(|s| s.as_str() != Some(paired_source))
                {
                    return Err("worker_token_scope_denied".into());
                }
                RelaySender::Worker(worker)
            }
            _ => return Err("subject outside paired role".into()),
        };

        // Pin only after authentication. If two relay paths deliver a first
        // message concurrently, only the identity accepted by the store wins.
        let now = now_ms();
        if dev.peer_kem_pk_b64.is_none() {
            change_devices(&self.ctx.store, |_, live| {
                let current = live.get_mut(&sender_id).filter(|row| {
                    !row.revoked && row.epoch == dev.epoch && row.exp_sec > now_ms() / 1000
                        && row.peer_kem_pk_b64.as_deref().is_none_or(|pinned| pinned == peer_pk_b64)
                }).ok_or_else(|| nola_store::StoreError::Conflict("pairing changed".into()))?;
                if current.peer_kem_pk_b64.is_none() {
                    current.peer_kem_pk_b64 = Some(peer_pk_b64.to_owned());
                }
                Ok(())
            }).map_err(|e| e.to_string())?;
        }
        let silent = {
            let mut seen = self.last_seen.lock().unwrap_or_else(|e| e.into_inner());
            let at = seen.entry(sender_id.clone()).or_insert(0);
            let silent = now.saturating_sub(*at) >= LAST_SEEN_GAP_MS;
            if silent { *at = now; }
            silent
        };
        if silent { super::note_device_seen(&self.ctx.store, &sender_id, now); }
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        if gen.stop.load(Ordering::Acquire) {
            return Err("relay stopped".into());
        }
        let peer = peers.entry(sender_id.clone()).or_insert_with(|| PeerSessionState {
            session_key,
            last_relay_idx: relay_idx,
            path_ack: None,
            dedup: SeqDedupWindow::new(),
            tx_seq: initial_monotonic_seq(),
            recent_events: VecDeque::with_capacity(RECENT_LOG_RING_SIZE),
        });
        let accepted = peer.dedup.accept(frame.seq);
        if matches!(sender, RelaySender::Mobile)
            && subject == format!("nola.r.{room}.cmd")
            && payload["kind"] == "mobile.hello" && payload["path_probe"] == true
        {
            let start = Instant::now();
            if accepted {
                let state = format!("nola.r.{room}.state");
                let ack = json!({ "kind": "state.path", "request_seq": frame.seq });
                let reply = Self::desktop_reply(gen, session_key, &state, peer.tx_seq, &ack)?;
                peer.tx_seq = peer.tx_seq.saturating_add(1);
                peer.path_ack = Some(PathAck {
                    request: frame.seq, nonce: frame.nonce.clone(), created: start, sent: 0, reply,
                });
            }
            let mask = 1u32.checked_shl(relay_idx as u32).unwrap_or(0);
            if let Some(ack) = peer.path_ack.as_mut().filter(|ack| {
                ack.request == frame.seq && ack.nonce == frame.nonce && ack.sent & mask == 0
                    && mask != 0 && ack.created.elapsed() < Duration::from_secs(3)
            }) {
                ack.sent |= mask;
                let reply = ack.reply.clone();
                drop(peers);
                if let Some(tx) = gen.senders.get(relay_idx) {
                    let result = if tx.send(reply).is_ok() { "queued" } else { "failed" };
                    log_mobile_probe(relay_idx, "probe", result, start);
                }
            }
            return Ok(None);
        }
        if !accepted {
            return Err("duplicate_seq".into());
        }
        peer.last_relay_idx = relay_idx;

        Ok(Some((sender_id, sender, session_key, payload)))
    }

    fn send_encrypted_to_peer(
        &self,
        gen: &BridgeGeneration,
        peer_id: &str,
        subject: &str,
        payload: &Value,
        record_in_ring: bool,
    ) -> Result<(), String> {
        let (session_key, seq, relay_idx) = {
            let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
            let peer = peers
                .get_mut(peer_id)
                .ok_or_else(|| format!("peer '{peer_id}' not active"))?;
            let seq = peer.tx_seq;
            peer.tx_seq = peer.tx_seq.saturating_add(1);
            if record_in_ring {
                if peer.recent_events.len() >= RECENT_LOG_RING_SIZE {
                    peer.recent_events.pop_front();
                }
                peer.recent_events.push_back(payload.clone());
            }
            (peer.session_key, seq, peer.last_relay_idx)
        };
        let reply = Self::desktop_reply(gen, session_key, subject, seq, payload)?;
        if let Some(tx) = gen.senders.get(relay_idx) {
            return tx.send(reply).map_err(|_| "relay sender stopped".to_owned());
        }
        Err("no active relay sender for peer".into())
    }

    fn handle_inbound_msg(
        self: &Arc<Self>,
        relay_idx: usize,
        gen: &Arc<BridgeGeneration>,
        subject: &str,
        raw: &[u8],
    ) {
        self.record_rx_bytes(raw.len() as u64);
        let Ok(frame) = serde_json::from_slice::<RelayEncryptedFrame>(raw) else {
            return;
        };
        // Admit frames in socket order. A later timestamp-based sequence can
        // otherwise overtake an earlier request while it reads the pairing
        // store, pushing the earlier request outside the receive window.
        let (sender_id, sender, session_key, payload) =
            match self.resolve_and_open_frame(relay_idx, gen, subject, &frame) {
                Ok(Some(v)) => v,
                Ok(None) | Err(_) => return,
            };

        // Keep long-lived streams and worker jobs off the socket reader, with a bounded slot cap.
        let is_approve_subject = subject == format!("nola.r.{}.approve", gen.identity.room_id);
        let Some(slot_guard) = try_acquire_dispatch_slot(&self.in_flight_dispatches) else {
            if matches!(sender, RelaySender::Mobile)
                && payload.get("kind").and_then(Value::as_str) == Some("http.request")
            {
                if let Some(req_id) = payload.get("req_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    let state_subject = format!("nola.r.{}.state", gen.identity.room_id);
                    let _ = self.send_encrypted_to_peer(
                        gen,
                        &sender_id,
                        &state_subject,
                        &json!({
                            "kind": "http.response",
                            "req_id": req_id,
                            "status": 503,
                            "headers": { "content-type": "application/json" },
                            "body_b64": BASE64_STD.encode(br#"{"error":"relay_bridge_busy"}"#),
                        }),
                        false,
                    );
                }
            }
            return;
        };
        let bridge = Arc::clone(self);
        let gen = Arc::clone(gen);
        if let Err(err) = std::thread::Builder::new()
            .name("nola-relay-dispatch".into())
            .spawn(move || {
                let _slot = slot_guard;
                if gen.stop.load(Ordering::Acquire) {
                    return;
                }
                if let RelaySender::Worker(worker) = sender {
                    bridge.handle_worker_message(
                        relay_idx, &gen, &sender_id, &session_key, worker, &payload,
                    );
                    return;
                }
                match payload.get("kind").and_then(Value::as_str) {
                    Some("mobile.hello") => {
                        let start = Instant::now();
                        let sent = bridge.handle_mobile_hello(&gen, &sender_id, &payload);
                        log_mobile_probe(relay_idx, "hello", if sent.is_ok() { "queued" } else { "failed" }, start);
                    }
                    Some("http.request") => {
                        bridge.handle_mobile_http_request(relay_idx, &gen, &sender_id, is_approve_subject, &payload);
                    }
                    Some("http.abort") => {
                        if let Some(req_id) = payload.get("req_id").and_then(Value::as_str) {
                            if let Some(flag) = bridge
                                .active_streams
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(&(sender_id, req_id.to_owned()))
                            {
                                flag.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    _ => {}
                }
            })
        {
            eprintln!("nola-relay-dispatch: {err}");
        }
    }

    fn handle_mobile_hello(&self, gen: &BridgeGeneration, peer_id: &str, payload: &Value) -> Result<(), String> {
        let active_conv = payload
            .get("active_conversation_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let runtime = crate::shared_conversation_runtime();
        let runtime_snapshot = active_conv.map(|cid| {
            let snap = crate::runtime_state::hydrated_conversation_snapshot(&self.ctx.store, &runtime, cid, None);
            serde_json::to_value(snap).unwrap_or(Value::Null)
        });
        let pending_interactions: Vec<Value> = runtime
            .interactions()
            .all_pending()
            .into_iter()
            .map(|item| {
                json!({
                    "conversation_id": item.conversation_id(),
                    "request_id": item.request_id(),
                })
            })
            .collect();
        let recent_events: Vec<Value> = self
            .peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(peer_id)
            .map(|p| p.recent_events.iter().cloned().collect())
            .unwrap_or_default();

        let state_subject = format!("nola.r.{}.state", gen.identity.room_id);
        let reply = json!({
            "proto": 1,
            "kind": "state.snapshot",
            "host_id": self.ctx.host_id,
            "source_store_epoch": crate::web_api::ensure_source_store_epoch(&self.ctx.store),
            "active_conversation_id": active_conv,
            "runtime_snapshot": runtime_snapshot,
            "pending_interactions": pending_interactions,
            "recent_events": recent_events,
            "server_time_ms": now_ms(),
        });
        self.send_encrypted_to_peer(gen, peer_id, &state_subject, &reply, false)
    }

    fn handle_mobile_http_request(
        &self,
        relay_idx: usize,
        gen: &BridgeGeneration,
        peer_id: &str,
        is_approve_subject: bool,
        payload: &Value,
    ) {
        let req_id = payload
            .get("req_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let method = payload
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
        let stream = payload.get("stream").and_then(Value::as_bool).unwrap_or(false);
        let state_subject = format!("nola.r.{}.state", gen.identity.room_id);
        let log_subject = format!("nola.r.{}.log", gen.identity.room_id);

        if req_id.is_empty() || !path.starts_with("/api/") || path.contains("..") || is_worker_http_path(path) {
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &state_subject,
                &json!({
                    "kind": "http.response",
                    "req_id": req_id,
                    "status": 400,
                    "headers": { "content-type": "application/json" },
                    "body_b64": BASE64_STD.encode(br#"{"error":"invalid_relay_http_path"}"#),
                }),
                false,
            );
            return;
        }

        // Defense-in-depth: .approve subject only serves approval/question/device-tool resolution routes.
        if is_approve_subject && !is_approve_http_path(path) {
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &state_subject,
                &json!({
                    "kind": "http.response",
                    "req_id": req_id,
                    "status": 403,
                    "headers": { "content-type": "application/json" },
                    "body_b64": BASE64_STD.encode(br#"{"error":"approve_subject_scope_denied"}"#),
                }),
                false,
            );
            return;
        }

        // Defense-in-depth: mobile relay peers cannot mutate host relay configuration/pairings.
        if super::api_route(path).is_some_and(|p| p.starts_with("relay/")) && method != "GET" {
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &state_subject,
                &json!({
                    "kind": "http.response",
                    "req_id": req_id,
                    "status": 403,
                    "headers": { "content-type": "application/json" },
                    "body_b64": BASE64_STD.encode(br#"{"error":"relay_admin_local_only"}"#),
                }),
                false,
            );
            return;
        }

        let url = format!("http://127.0.0.1:{}{}", self.ctx.web_port, path);
        let mut client_builder = reqwest::blocking::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        // Never impose a hard total wall-clock timeout on streaming SSE turns (which can legitimately
        // run >10 minutes while emitting 5s keepalives); keep the 60s cap for non-streaming requests.
        if !stream {
            client_builder = client_builder.timeout(Duration::from_secs(60));
        }
        let Ok(client) = client_builder.build() else {
            return;
        };
        let Ok(req_method) = reqwest::Method::from_bytes(method.as_bytes()) else {
            return;
        };
        let mut builder = client
            .request(req_method, &url)
            .header("Authorization", format!("Bearer {}", self.ctx.access_token))
            .header("X-Nola-Relay-Ingress", "1")
            .header("X-Nola-Relay-Device", peer_id);

        if let Some(hdrs) = payload.get("headers").and_then(Value::as_object) {
            for (k, v) in hdrs {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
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
                    if let Some(vs) = v.as_str() {
                        builder = builder.header(k.as_str(), vs);
                    }
                }
            }
        }
        if let Some(body_b64) = payload.get("body_b64").and_then(Value::as_str) {
            if let Ok(bytes) = BASE64_STD.decode(body_b64) {
                builder = builder.body(bytes);
            }
        } else if let Some(body_str) = payload.get("body").and_then(Value::as_str) {
            builder = builder.body(body_str.to_string());
        }

        let start = Instant::now();
        let upstream = builder.send();
        // Avoid a log line for every publication of a live answer.
        if let Some(phase) = super::local_proxy::short_mobile_read(payload).filter(|&p| p != "journal") {
            let result = upstream.as_ref().map(|r| r.status().as_u16().to_string())
                .unwrap_or_else(|_| "failed".to_owned());
            log_mobile_probe(relay_idx, phase, &result, start);
        }
        let resp = match upstream {
            Ok(r) => r,
            Err(e) => {
                let err_json = json!({ "error": "relay_upstream_failed", "message": e.to_string() }).to_string();
                let _ = self.send_encrypted_to_peer(
                    gen,
                    peer_id,
                    &state_subject,
                    &json!({
                        "kind": "http.response",
                        "req_id": req_id,
                        "status": 502,
                        "headers": { "content-type": "application/json" },
                        "body_b64": BASE64_STD.encode(err_json.as_bytes()),
                    }),
                    false,
                );
                return;
            }
        };

        let status = resp.status().as_u16();
        let mut resp_headers = BTreeMap::new();
        for (k, v) in resp.headers() {
            if let Ok(vs) = v.to_str() {
                let kl = k.as_str().to_ascii_lowercase();
                if !matches!(kl.as_str(), "set-cookie" | "transfer-encoding" | "connection") {
                    resp_headers.insert(kl, vs.to_string());
                }
            }
        }
        let is_sse = resp_headers
            .get("content-type")
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

        if stream && is_sse {
            let cancel = Arc::new(AtomicBool::new(false));
            let stream_key = (peer_id.to_owned(), req_id.clone());
            if let Some(previous) = self.active_streams
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stream_key.clone(), Arc::clone(&cancel))
            {
                previous.store(true, Ordering::Release);
            }
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &log_subject,
                &json!({
                    "kind": "http.stream_start",
                    "req_id": req_id,
                    "status": status,
                    "headers": resp_headers,
                }),
                false,
            );

            // 150-200ms local stream coalescing per RFC-002 Section 3.3, flushing on timer even when
            // upstream pauses, and immediately on control/interactive events.
            let (line_tx, line_rx) = mpsc::sync_channel::<String>(64);
            let reader_cancel = Arc::clone(&cancel);
            let reader_stop = Arc::clone(&gen.stop);
            let _ = std::thread::Builder::new()
                .name("nola-relay-sse-read".into())
                .spawn(move || {
                    let mut reader = BufReader::new(resp);
                    let mut line = String::new();
                    loop {
                        if reader_cancel.load(Ordering::Acquire) || reader_stop.load(Ordering::Acquire) {
                            break;
                        }
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                if line_tx.send(std::mem::take(&mut line)).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });

            let mut batch = Vec::new();
            let mut batch_started = Instant::now();
            loop {
                if cancel.load(Ordering::Acquire) || gen.stop.load(Ordering::Acquire) {
                    break;
                }
                let wait = if batch.is_empty() {
                    Duration::from_millis(250)
                } else {
                    SSE_BATCH_WINDOW.saturating_sub(batch_started.elapsed())
                };
                match line_rx.recv_timeout(wait) {
                    Ok(line) => {
                        let urgent = line.contains("permission_requested")
                            || line.contains("approval_requested")
                            || line.contains("user_question")
                            || line.contains("question_requested")
                            || line.contains("device_tool_request")
                            || line.contains("stream_reset")
                            || line.contains("StreamReset")
                            || line.contains("turn_completed")
                            || line.contains("[DONE]")
                            || line.contains("\"type\":\"done\"")
                            || line.contains("\"type\":\"error\"");
                        if batch.is_empty() {
                            batch_started = Instant::now();
                        }
                        batch.extend_from_slice(line.as_bytes());
                        if urgent
                            || batch.len() >= 32 * 1024
                            || batch_started.elapsed() >= SSE_BATCH_WINDOW
                        {
                            let chunk_msg = json!({
                                "kind": "http.stream_chunk",
                                "req_id": req_id,
                                "data_b64": BASE64_STD.encode(&batch),
                            });
                            let _ = self.send_encrypted_to_peer(gen, peer_id, &log_subject, &chunk_msg, true);
                            batch.clear();
                            batch_started = Instant::now();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !batch.is_empty() {
                            let chunk_msg = json!({
                                "kind": "http.stream_chunk",
                                "req_id": req_id,
                                "data_b64": BASE64_STD.encode(&batch),
                            });
                            let _ = self.send_encrypted_to_peer(gen, peer_id, &log_subject, &chunk_msg, true);
                            batch.clear();
                            batch_started = Instant::now();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            let mut streams = self.active_streams.lock().unwrap_or_else(|e| e.into_inner());
            if !streams.get(&stream_key).is_some_and(|current| Arc::ptr_eq(current, &cancel)) {
                return;
            }
            streams.remove(&stream_key);
            drop(streams);
            if !batch.is_empty() {
                let chunk_msg = json!({
                    "kind": "http.stream_chunk",
                    "req_id": req_id,
                    "data_b64": BASE64_STD.encode(&batch),
                });
                let _ = self.send_encrypted_to_peer(gen, peer_id, &log_subject, &chunk_msg, true);
            }
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &log_subject,
                &json!({ "kind": "http.stream_end", "req_id": req_id }),
                false,
            );
            return;
        }

        let mut body = Vec::new();
        let _ = resp.take(MAX_HTTP_RESPONSE_BYTES as u64).read_to_end(&mut body);
        if status == 200 && super::blocks::eligible(path) {
            if let Some((patch, changed)) = super::blocks::encode(&payload["blocks_v1"], &body) {
                let _ = self.send_encrypted_to_peer(gen, peer_id, &state_subject, &json!({
                    "kind": "http.response", "req_id": req_id, "status": status,
                    "headers": resp_headers, "blocks_v1": patch, "body_b64": BASE64_STD.encode(changed),
                }), false);
                return;
            }
        }
        if body.len() <= MAX_HTTP_CHUNK_BYTES {
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &state_subject,
                &json!({
                    "kind": "http.response",
                    "req_id": req_id,
                    "status": status,
                    "headers": resp_headers,
                    "body_b64": BASE64_STD.encode(&body),
                }),
                false,
            );
        } else {
            let total_chunks = body.len().div_ceil(MAX_HTTP_CHUNK_BYTES);
            for (i, chunk) in body.chunks(MAX_HTTP_CHUNK_BYTES).enumerate() {
                let _ = self.send_encrypted_to_peer(
                    gen,
                    peer_id,
                    &state_subject,
                    &json!({
                        "kind": "http.response_chunk",
                        "req_id": req_id,
                        "status": status,
                        "headers": if i == 0 { json!(resp_headers) } else { Value::Null },
                        "chunk_index": i,
                        "total_chunks": total_chunks,
                        "body_b64": BASE64_STD.encode(chunk),
                    }),
                    false,
                );
            }
        }
    }

    fn handle_worker_message(
        &self,
        relay_idx: usize,
        gen: &BridgeGeneration,
        peer_id: &str,
        session_key: &[u8; 32],
        mut worker: verify_runtime::VerifyWorkerTokenRecord,
        payload: &Value,
    ) {
        let req_id = payload
            .get("req_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let kind = payload.get("kind").and_then(Value::as_str).unwrap_or("");
        let reply_subject = format!("nola.r.{}.jobs.{peer_id}", gen.identity.room_id);

        if req_id.is_empty() || req_id.len() > 128 {
            return;
        }
        if let Err((code, msg)) = verify_runtime::bind_or_verify_worker_os(
            &self.ctx.store,
            &mut worker,
            payload.get("reported_os").and_then(Value::as_str),
        ) {
            let _ = self.send_encrypted_to_peer(
                gen,
                peer_id,
                &reply_subject,
                &json!({ "kind": "worker.reply", "req_id": req_id, "ok": false, "error": format!("{code}: {msg}") }),
                false,
            );
            return;
        }

        let result: Result<Value, String> = match kind {
            "worker.heartbeat" => worker_heartbeat(&self.ctx.store, &worker, payload, true)
                .map_err(|(c, m)| format!("{c}: {m}")),
            "worker.pull" => {
                let slot_id = payload["slot_id"].as_u64().unwrap_or(0) as usize;
                let lockfile_hashes = str_vec(&payload["lockfile_hashes"]);
                let task_scope = payload["task_scope"].as_str().unwrap_or("all");
                verify_runtime::pull_worker_job_scoped(
                    &self.ctx.store,
                    &worker,
                    slot_id,
                    &lockfile_hashes,
                    true,
                    payload["model_source"].as_str(),
                    task_scope,
                    payload["question_protocol"] == 1,
                    payload["assignment_protocol"] == 1,
                )
                .map(|job| verify_runtime::model::pull_payload(&self.ctx.store, job))
                .map_err(|(c, m)| format!("{c}: {m}"))
            }
            "worker.question" | "worker.model" => {
                dispatch_job_rpc(&self.ctx.store, &worker, JobEndpoint::Relay, payload)
                    .map_err(|(code, message)| format!("{code}: {message}"))
            }
            "worker.renew" => {
                let job_id = payload["job_id"].as_str().unwrap_or("");
                let lease_id = payload["lease_id"].as_str();
                let progress = payload["progress"].as_str().map(ToString::to_string);
                verify_runtime::renew_worker_job(&self.ctx.store, &worker, lease_id, job_id, progress)
                    .map(|(job, cancel)| json!({ "ok": true, "job": job.receipt(), "cancel": cancel }))
                    .map_err(|(c, m)| format!("{c}: {m}"))
            }
            "worker.upload_blob" => {
                let job_id = payload["job_id"].as_str().unwrap_or("");
                let lease_id = payload["lease_id"].as_str();
                let name = payload["name"].as_str().unwrap_or("");
                let content_type = payload["content_type"]
                    .as_str()
                    .unwrap_or("application/octet-stream");
                let bytes = payload["data_base64"]
                    .as_str()
                    .ok_or_else(|| "missing data_base64".to_string())
                    .and_then(|s| BASE64_STD.decode(s).map_err(|e| e.to_string()));
                bytes.and_then(|b| {
                    verify_runtime::record_worker_blob(
                        &self.ctx.store,
                        &worker,
                        lease_id,
                        job_id,
                        name,
                        content_type,
                        &b,
                    )
                    .map(|artifact| json!({ "ok": true, "artifact": artifact }))
                    .map_err(|(c, m)| format!("{c}: {m}"))
                })
            }
            "worker.complete" => {
                let job_id = payload["job_id"].as_str().unwrap_or("");
                let lease_id = payload["lease_id"].as_str();
                let status = payload["status"].as_str().unwrap_or("failed");
                let exit_code = payload["exit_code"].as_i64().and_then(|v| i32::try_from(v).ok());
                let summary = payload["summary"].as_str().unwrap_or("").to_string();
                verify_runtime::complete_worker_job(
                    &self.ctx.store,
                    &worker,
                    lease_id,
                    job_id,
                    status,
                    exit_code,
                    summary,
                )
                .map(|(job, run)| json!({ "ok": true, "job": job.receipt(), "run": run }))
                .map_err(|(c, m)| format!("{c}: {m}"))
            }
            "worker.claim_bundle" => {
                self.handle_worker_claim_bundle(peer_id, &worker, payload)
            }
            "worker.bundle_fetched" => {
                if let Some(lease_key) = payload["bundle_lease_id"].as_str() {
                    self.active_bundle_hosts
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(lease_key);
                }
                Ok(json!({ "ok": true }))
            }
            "worker.blob_request" => {
                self.handle_worker_blob_request(relay_idx, gen, peer_id, &worker, session_key, payload)
            }
            other => Err(format!("unknown worker relay kind '{other}'")),
        };

        let reply = match result {
            Ok(mut val) => {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("kind".into(), json!("worker.reply"));
                    obj.insert("req_id".into(), json!(req_id));
                }
                val
            }
            Err(err) => json!({
                "kind": "worker.reply",
                "req_id": req_id,
                "ok": false,
                "error": err,
            }),
        };
        let _ = self.send_encrypted_to_peer(gen, peer_id, &reply_subject, &reply, false);
    }

    fn handle_worker_claim_bundle(
        &self,
        peer_id: &str,
        worker: &verify_runtime::VerifyWorkerTokenRecord,
        payload: &Value,
    ) -> Result<Value, String> {
        let run_id = payload["run_id"]
            .as_str()
            .ok_or_else(|| "missing run_id".to_string())?;
        let epoch = payload["epoch"]
            .as_u64()
            .ok_or_else(|| "missing epoch".to_string())? as u32;
        let bundle_path = verify_runtime::verify_worker_bundle_access(
            &self.ctx.store,
            worker,
            run_id,
            epoch,
        )
        .map_err(|(c, m)| format!("{c}: {m}"))?;

        // Prune stale bundle hosts older than 90s.
        {
            let mut hosts = self
                .active_bundle_hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            hosts.retain(|_, h| h.started_at.elapsed() < Duration::from_secs(90));
        }

        let mut data_sources: Vec<Value> = Vec::new();
        let mut bundle_lease_id: Option<String> = None;

        if let (Some(worker_nodekey), Some(helper_path)) = (
            payload["tailcat_client_pubkey"]
                .as_str()
                .filter(|s| s.starts_with("nodekey:")),
            self.ctx
                .tailcat_helper
                .clone()
                .or_else(super::default_tailcat_helper_path),
        ) {
            if let Ok((lease_id, addr, stream_token)) =
                self.spawn_tailcat_bundle_host(&helper_path, &bundle_path, run_id, worker_nodekey)
            {
                bundle_lease_id = Some(lease_id);
                data_sources.push(json!({
                    "type": "tailcat",
                    "addr": addr,
                    "stream_token": stream_token,
                    "timeout_ms": 5000,
                    "min_bytes_per_sec": 204800,
                    "slow_window_ms": 3000,
                }));
            }
        }

        // Each download deletes its object and scopes ownership to peer_id so sibling
        // workers in the same room can never read or delete one another's ciphertext.
        let blob_id = format!("b_{peer_id}_{}", hex::encode(random_bytes::<16>()?));
        data_sources.push(json!({
            "type": "relay_blob_lazy",
            "blob_id": blob_id,
            "max_bytes": 67_108_864u64,
        }));

        Ok(json!({
            "ok": true,
            "proto": 1,
            "run_id": run_id,
            "epoch": epoch,
            "bundle_lease_id": bundle_lease_id,
            "data_sources": data_sources,
        }))
    }

    fn spawn_tailcat_bundle_host(
        &self,
        helper_path: &PathBuf,
        bundle_path: &PathBuf,
        run_id: &str,
        worker_nodekey: &str,
    ) -> Result<(String, String, String), String> {
        let mut cmd = crate::web_server::verified_tailcat_command_pub(
            helper_path,
            self.ctx.tailcat_helper_sha256.as_deref(),
        )?;
        let stream_token = hex::encode(random_bytes::<32>()?);
        let simulate_bps = std::env::var("NOLA_TAILCAT_SIMULATE_BPS")
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn nola-tailcat bundle_host: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("missing bundle_host stdin")?;
        let stdout = child.stdout.take().ok_or("missing bundle_host stdout")?;
        let canonical_bundle = bundle_path
            .canonicalize()
            .map_err(|e| format!("canonicalize bundle: {e}"))?;
        let mut cfg = json!({
            "bundlePath": canonical_bundle.to_string_lossy(),
            "runId": run_id,
            "streamToken": stream_token,
            "allowedClientKeys": [worker_nodekey],
        });
        if simulate_bps > 0 {
            cfg["simulateBytesPerSec"] = json!(simulate_bps);
        }
        let frame = json!({
            "version": 1,
            "kind": "bundle_host",
            "bundleHost": cfg,
        });
        serde_json::to_writer(&mut stdin, &frame).map_err(|e| e.to_string())?;
        stdin
            .write_all(b"\n")
            .and_then(|_| stdin.flush())
            .map_err(|e| e.to_string())?;

        let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
        let _ = std::thread::Builder::new()
            .name("nola-tailcat-ready".into())
            .spawn(move || {
                let mut line = String::new();
                let res = BufReader::new(stdout)
                    .take(64 * 1024)
                    .read_line(&mut line)
                    .map(|_| line)
                    .map_err(|e| format!("read bundle_host ready: {e}"));
                let _ = ready_tx.send(res);
            });
        let line = match ready_rx.recv_timeout(BUNDLE_HELPER_READY_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(e)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out waiting for nola-tailcat bundle_host ready".into());
            }
        };
        let parsed: Value = serde_json::from_str(&line).map_err(|e| format!("parse ready: {e}"))?;
        if parsed["event"] != "ready" {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("bundle_host failed: {parsed}"));
        }
        let addr = parsed["address"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing bundle_host address")?
            .to_string();
        let lease_id = hex::encode(random_bytes::<8>()?);
        // Re-park stdin inside child by leaking? Better: keep stdin alive in a dedicated drop guard?
        // Instead, put stdin back on child! `child.stdin = Some(stdin);` keeps the pipe open until ActiveBundleHost drops!
        child.stdin = Some(stdin);
        self.active_bundle_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                lease_id.clone(),
                ActiveBundleHost {
                    child,
                    started_at: Instant::now(),
                },
            );
        Ok((lease_id, addr, stream_token))
    }

    fn handle_worker_blob_request(
        &self,
        relay_idx: usize,
        gen: &BridgeGeneration,
        peer_id: &str,
        worker: &verify_runtime::VerifyWorkerTokenRecord,
        session_key: &[u8; 32],
        payload: &Value,
    ) -> Result<Value, String> {
        let run_id = payload["run_id"]
            .as_str()
            .ok_or_else(|| "missing run_id".to_string())?;
        let epoch = payload["epoch"]
            .as_u64()
            .ok_or_else(|| "missing epoch".to_string())? as u32;
        let expected_prefix = format!("b_{peer_id}_");
        let blob_id = payload["blob_id"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.starts_with(&expected_prefix)
                    && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            })
            .ok_or_else(|| "invalid or unauthorized blob_id".to_string())?;

        // Tear down any superseded tailcat bundle host for this transfer.
        if let Some(lease_key) = payload["bundle_lease_id"].as_str() {
            self.active_bundle_hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(lease_key);
        }

        let bundle_path = verify_runtime::verify_worker_bundle_access(
            &self.ctx.store,
            worker,
            run_id,
            epoch,
        )
        .map_err(|(c, m)| format!("{c}: {m}"))?;
        let raw_bundle = fs::read(&bundle_path).map_err(|e| format!("read bundle: {e}"))?;
        let plain_sha256 = sha256_hex(&raw_bundle);
        let blob_key = derive_blob_key(session_key, blob_id)?;
        let sealed = seal_blob_bytes(&blob_key, &gen.identity.room_id, blob_id, &raw_bundle)?;

        let relay_ws = gen
            .relays
            .get(relay_idx)
            .or_else(|| gen.relays.first())
            .ok_or_else(|| "no relay available for blob upload".to_string())?;
        let http_origin = relay_ws_to_http_origin(relay_ws)?;
        let blob_url = format!("{http_origin}/blobs/{}/{blob_id}", gen.identity.room_id);
        let auth_token =
            build_desktop_blob_auth_token(&gen.identity, "PUT", blob_id, DESKTOP_DEVICE_ID)?;

        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| e.to_string())?;
        let sealed_len = sealed.len() as u64;
        let resp = client
            .put(&blob_url)
            .header("Authorization", format!("Bearer {auth_token}"))
            .header("Content-Type", "application/octet-stream")
            .body(sealed)
            .send()
            .map_err(|e| format!("relay blob upload failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("relay blob upload returned {}", resp.status()));
        }
        self.record_tx_bytes(sealed_len);

        Ok(json!({
            "ok": true,
            "kind": "blob.ready",
            "relay_http_origin": http_origin,
            "blob_id": blob_id,
            "size_bytes": raw_bundle.len(),
            "sha256": plain_sha256,
        }))
    }
}
