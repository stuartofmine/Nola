// SPDX-License-Identifier: Apache-2.0
//! RFC-002 Distributed Relay & Hybrid Transport Core Module.
//! Single Source of Truth in Rust Core for relay identity, role-bound pairing tickets,
//! multi-homed desktop relay bridging, and ordered client/worker relay failover.

pub mod crypto;
pub mod desktop_bridge;
pub mod local_proxy;
pub mod nats_ws;
pub mod qr;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use nola_store::{Store, Vault};
use nola_types::{new_id, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::resolve_vault_path_for_store;
use crypto::{
    base64url_decode, base64url_encode, decode_room_sign_pk, random_bytes, sign_cap_ticket,
    verify_cap_ticket, CapTicketPayload, RelayDesktopIdentity, RELAY_PROTO_VERSION,
};
use nats_ws::{resolve_default_relays, validate_relay_list, DEFAULT_PUBLIC_RELAYS};

pub const DEFAULT_RELAY_APP_URL: &str = "https://app.nola.top";
const KV_RELAY_CONFIG: &str = "relay:config:v1";
const KV_RELAY_DEVICES: &str = "relay:devices:v1";
const VAULT_RELAY_IDENTITY: &str = "relay:desktop_identity:v1";
const KV_RELAY_IDENTITY_FALLBACK: &str = "relay:desktop_identity_fallback:v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayConfig {
    pub enabled: bool,
    pub relays: Vec<String>,
    pub app_url: String,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            relays: resolve_default_relays(),
            app_url: DEFAULT_RELAY_APP_URL.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayPairedDevice {
    pub device_id: String,
    pub role: String, // "mobile" | "worker"
    pub label: String,
    pub epoch: u64,
    pub exp_sec: i64,
    pub created_at_ms: i64,
    pub pair_psk_b64: String,
    #[serde(default)]
    pub peer_kem_pk_b64: Option<String>,
    #[serde(default)]
    pub worker_token_id: Option<String>,
    #[serde(default)]
    pub worker_node_id: Option<String>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub last_seen_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ParsedRelayPairing {
    pub proto: u8,
    pub room_id: String,
    pub desktop_sign_pk: [u8; 32],
    pub cap_ticket: String,
    pub device_id: String,
    pub role: String,
    pub epoch: u64,
    pub desktop_kem_pk: [u8; 32],
    pub pair_psk: [u8; 32],
    pub relays: Vec<String>,
    pub worker_token: Option<String>,
    pub probe_interval_ms: Option<u64>,
}

pub fn load_relay_config(store: &Store) -> RelayConfig {
    let mut cfg: RelayConfig = store
        .get_kv(KV_RELAY_CONFIG)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    if let Ok(env_relays) = std::env::var("NOLA_RELAYS") {
        let items: Vec<String> = env_relays
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if let Ok(valid) = validate_relay_list(&items) {
            cfg.relays = valid;
        }
    }
    if cfg.relays.is_empty() {
        cfg.relays = resolve_default_relays();
    }
    if cfg.app_url.trim().is_empty() {
        cfg.app_url = DEFAULT_RELAY_APP_URL.to_string();
    }
    cfg
}

pub fn save_relay_config(store: &Store, cfg: &RelayConfig) -> Result<(), String> {
    let valid_relays = validate_relay_list(&cfg.relays)?;
    let normalized = RelayConfig {
        enabled: cfg.enabled,
        relays: valid_relays,
        app_url: cfg.app_url.trim().trim_end_matches('/').to_string(),
    };
    let val = serde_json::to_value(&normalized).map_err(|e| e.to_string())?;
    store.set_kv(KV_RELAY_CONFIG, &val).map_err(|e| e.to_string())
}

pub fn load_or_create_desktop_identity(store: &Store) -> Result<RelayDesktopIdentity, String> {
    if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
        if let Ok(Some(raw)) = vault.get_secret(VAULT_RELAY_IDENTITY) {
            if let Ok(id) = serde_json::from_str::<RelayDesktopIdentity>(&raw) {
                return Ok(id);
            }
        }
        let generated = RelayDesktopIdentity::generate(1)?;
        let serialized = serde_json::to_string(&generated).map_err(|e| e.to_string())?;
        let _ = vault.set_secret(VAULT_RELAY_IDENTITY, &serialized);
        return Ok(generated);
    }
    if let Ok(Some(v)) = store.get_kv(KV_RELAY_IDENTITY_FALLBACK) {
        if let Ok(id) = serde_json::from_value::<RelayDesktopIdentity>(v) {
            return Ok(id);
        }
    }
    let generated = RelayDesktopIdentity::generate(1)?;
    let val = serde_json::to_value(&generated).map_err(|e| e.to_string())?;
    store
        .set_kv(KV_RELAY_IDENTITY_FALLBACK, &val)
        .map_err(|e| e.to_string())?;
    Ok(generated)
}

pub fn rotate_desktop_identity(store: &Store) -> Result<RelayDesktopIdentity, String> {
    let prev_epoch = load_or_create_desktop_identity(store)
        .map(|i| i.epoch)
        .unwrap_or(1);
    let fresh = RelayDesktopIdentity::generate(prev_epoch.saturating_add(1))?;
    if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
        let serialized = serde_json::to_string(&fresh).map_err(|e| e.to_string())?;
        let _ = vault.set_secret(VAULT_RELAY_IDENTITY, &serialized);
    } else {
        let val = serde_json::to_value(&fresh).map_err(|e| e.to_string())?;
        store
            .set_kv(KV_RELAY_IDENTITY_FALLBACK, &val)
            .map_err(|e| e.to_string())?;
    }
    // Clear paired devices on full room rotation.
    let empty: BTreeMap<String, RelayPairedDevice> = BTreeMap::new();
    let _ = save_paired_devices(store, &empty);
    Ok(fresh)
}

pub fn load_paired_devices(store: &Store) -> BTreeMap<String, RelayPairedDevice> {
    store
        .get_kv(KV_RELAY_DEVICES)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save_paired_devices(
    store: &Store,
    devices: &BTreeMap<String, RelayPairedDevice>,
) -> Result<(), String> {
    let val = serde_json::to_value(devices).map_err(|e| e.to_string())?;
    store.set_kv(KV_RELAY_DEVICES, &val).map_err(|e| e.to_string())
}

fn encode_relays_param(relays: &[String]) -> String {
    let defaults: Vec<String> = DEFAULT_PUBLIC_RELAYS.iter().map(|s| (*s).to_string()).collect();
    if relays == defaults {
        "default".to_string()
    } else {
        base64url_encode(relays.join(",").as_bytes())
    }
}

pub fn build_mobile_pairing_url(
    app_url: &str,
    room_id: &str,
    cap_ticket: &str,
    desktop_kem_pk_b64: &str,
    pair_psk_b64: &str,
    relays: &[String],
) -> String {
    let base = app_url.trim().trim_end_matches('/');
    let relays_param = encode_relays_param(relays);
    format!(
        "{base}/#v={RELAY_PROTO_VERSION}&r={room_id}&ct={cap_ticket}&pk={desktop_kem_pk_b64}&psk={pair_psk_b64}&relays={relays_param}"
    )
}

pub fn build_worker_pairing_uri(
    room_id: &str,
    cap_ticket: &str,
    desktop_kem_pk_b64: &str,
    pair_psk_b64: &str,
    worker_token: &str,
    relays: &[String],
) -> String {
    let relays_param = encode_relays_param(relays);
    format!(
        "nola-worker-relay://#v={RELAY_PROTO_VERSION}&r={room_id}&ct={cap_ticket}&pk={desktop_kem_pk_b64}&psk={pair_psk_b64}&wt={worker_token}&relays={relays_param}"
    )
}

pub fn parse_relay_pairing_url(raw: &str) -> Result<ParsedRelayPairing, String> {
    let trimmed = raw.trim();
    let (_, fragment) = trimmed
        .split_once('#')
        .ok_or_else(|| "relay pairing URL missing #fragment".to_string())?;
    let mut map = BTreeMap::new();
    for pair in fragment.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let proto: u8 = map
        .get("v")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "missing or invalid v parameter".to_string())?;
    if proto != RELAY_PROTO_VERSION {
        return Err(format!("unsupported relay pairing version v={proto}"));
    }
    let room_id = map
        .get("r")
        .cloned()
        .ok_or_else(|| "missing room_id (r)".to_string())?;
    let desktop_sign_pk = decode_room_sign_pk(&room_id)?;
    let cap_ticket = map
        .get("ct")
        .cloned()
        .ok_or_else(|| "missing cap_ticket (ct)".to_string())?;
    let now_sec = now_ms() / 1000;
    let payload = verify_cap_ticket(&room_id, &cap_ticket, now_sec)?;

    let pk_raw = base64url_decode(
        map.get("pk")
            .ok_or_else(|| "missing desktop_kem_pk (pk)".to_string())?,
    )?;
    let desktop_kem_pk: [u8; 32] = pk_raw
        .try_into()
        .map_err(|_| "invalid desktop_kem_pk length".to_string())?;

    let psk_raw = base64url_decode(
        map.get("psk")
            .ok_or_else(|| "missing pair_psk (psk)".to_string())?,
    )?;
    let pair_psk: [u8; 32] = psk_raw
        .try_into()
        .map_err(|_| "invalid pair_psk length".to_string())?;

    let relays = match map.get("relays").map(String::as_str) {
        None | Some("") | Some("default") => DEFAULT_PUBLIC_RELAYS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        Some(encoded) => {
            let decoded = base64url_decode(encoded)?;
            let text = String::from_utf8(decoded)
                .map_err(|_| "invalid utf-8 in relays parameter".to_string())?;
            let items: Vec<String> = text
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            validate_relay_list(&items)?
        }
    };
    let probe_interval_ms = map.get("probe_ms").and_then(|s| s.parse::<u64>().ok());

    Ok(ParsedRelayPairing {
        proto,
        room_id,
        desktop_sign_pk,
        cap_ticket,
        device_id: payload.device_id,
        role: payload.role,
        epoch: payload.epoch,
        desktop_kem_pk,
        pair_psk,
        relays,
        worker_token: map.get("wt").cloned().filter(|s| !s.is_empty()),
        probe_interval_ms,
    })
}

/// Canonical Core command: `relay_status`
pub fn cmd_relay_status(store: &Store, live_health: Option<Vec<Value>>) -> Result<Value, (&'static str, String)> {
    let cfg = load_relay_config(store);
    let id = load_or_create_desktop_identity(store).map_err(|e| ("internal_error", e))?;
    let devices = load_paired_devices(store);
    let device_list: Vec<Value> = devices
        .values()
        .filter(|d| !d.revoked)
        .map(|d| {
            json!({
                "device_id": d.device_id,
                "role": d.role,
                "label": d.label,
                "epoch": d.epoch,
                "exp_sec": d.exp_sec,
                "created_at_ms": d.created_at_ms,
                "last_seen_ms": d.last_seen_ms,
                "bound": d.peer_kem_pk_b64.is_some(),
                "worker_node_id": d.worker_node_id,
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "proto": RELAY_PROTO_VERSION,
        "enabled": cfg.enabled,
        "room_id": id.room_id,
        "epoch": id.epoch,
        "relays": cfg.relays,
        "app_url": cfg.app_url,
        "relay_health": live_health.unwrap_or_default(),
        "paired_devices": device_list,
    }))
}

/// Canonical Core command: `relay_configure`
pub fn cmd_relay_configure(store: &Store, args: &Value) -> Result<Value, (&'static str, String)> {
    let mut cfg = load_relay_config(store);
    if let Some(en) = args.get("enabled").and_then(Value::as_bool) {
        cfg.enabled = en;
    }
    if let Some(arr) = args.get("relays").and_then(Value::as_array) {
        let items: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
        cfg.relays = validate_relay_list(&items).map_err(|e| ("invalid_params", e))?;
    } else if args.get("reset_relays").and_then(Value::as_bool) == Some(true) {
        cfg.relays = DEFAULT_PUBLIC_RELAYS.iter().map(|s| (*s).to_string()).collect();
    }
    if let Some(app_url) = args.get("app_url").and_then(Value::as_str) {
        let trimmed = app_url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            if !trimmed.starts_with("https://") && !trimmed.starts_with("http://127.0.0.1") && !trimmed.starts_with("http://localhost") {
                return Err(("invalid_params", "app_url must use https:// (or localhost/127.0.0.1 for local dev)".into()));
            }
            cfg.app_url = trimmed.to_string();
        }
    }
    save_relay_config(store, &cfg).map_err(|e| ("invalid_params", e))?;
    cmd_relay_status(store, None)
}

/// Canonical Core command: `relay_pair_create`
pub fn cmd_relay_pair_create(store: &Store, args: &Value) -> Result<Value, (&'static str, String)> {
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("mobile")
        .trim()
        .to_ascii_lowercase();
    if role != "mobile" && role != "worker" {
        return Err(("invalid_params", "role must be 'mobile' or 'worker'".into()));
    }
    let cfg = load_relay_config(store);
    let identity = load_or_create_desktop_identity(store).map_err(|e| ("internal_error", e))?;
    let kem_pk_b64 = identity
        .kem_public_key_b64()
        .map_err(|e| ("internal_error", e))?;

    let default_ttl = if role == "worker" { 30 * 24 * 3600 } else { 7 * 24 * 3600 };
    let ttl_sec = args
        .get("ttl_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(default_ttl)
        .clamp(300, 90 * 24 * 3600) as i64;
    let now_sec = now_ms() / 1000;
    let exp_sec = now_sec + ttl_sec;

    let prefix = if role == "worker" { "wrk" } else { "mob" };
    let short_rand = hex::encode(random_bytes::<6>().map_err(|e| ("internal_error", e))?);
    let device_id = format!("{prefix}_{short_rand}");
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if role == "worker" {
                format!("worker-{short_rand}")
            } else {
                format!("mobile-{short_rand}")
            }
        });

    let pair_psk = random_bytes::<32>().map_err(|e| ("internal_error", e))?;
    let pair_psk_b64 = base64url_encode(&pair_psk);
    let ticket_payload = CapTicketPayload {
        v: 1,
        room_id: identity.room_id.clone(),
        role: role.clone(),
        device_id: device_id.clone(),
        exp: exp_sec,
        epoch: identity.epoch,
    };
    let cap_ticket = sign_cap_ticket(&identity, &ticket_payload).map_err(|e| ("internal_error", e))?;

    let mut worker_token_plain: Option<String> = None;
    let mut worker_token_id: Option<String> = None;
    let mut worker_node_id: Option<String> = None;
    if role == "worker" {
        let node_id = args
            .get("node_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&label);
        let os = args
            .get("os")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if cfg!(target_os = "macos") {
                "macos"
            } else if cfg!(target_os = "windows") {
                "windows"
            } else {
                "linux"
            });
        let allowed_caps: Vec<String> = args
            .get("allowed_caps")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                    .collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty())
            .unwrap_or_else(|| vec!["default".to_string()]);
        let (tok, rec) = crate::verify_runtime::issue_scoped_worker_token(store, node_id, os, allowed_caps, None)?;
        worker_token_plain = Some(tok);
        worker_token_id = Some(rec.token_id);
        worker_node_id = Some(rec.node_id);
    }

    let mut devices = load_paired_devices(store);
    devices.insert(
        device_id.clone(),
        RelayPairedDevice {
            device_id: device_id.clone(),
            role: role.clone(),
            label: label.clone(),
            epoch: identity.epoch,
            exp_sec,
            created_at_ms: now_ms(),
            pair_psk_b64: pair_psk_b64.clone(),
            peer_kem_pk_b64: None,
            worker_token_id,
            worker_node_id: worker_node_id.clone(),
            revoked: false,
            last_seen_ms: 0,
        },
    );
    save_paired_devices(store, &devices).map_err(|e| ("storage_error", e))?;

    let app_url = args
        .get("app_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.app_url);

    let pairing_url = if role == "worker" {
        build_worker_pairing_uri(
            &identity.room_id,
            &cap_ticket,
            &kem_pk_b64,
            &pair_psk_b64,
            worker_token_plain.as_deref().unwrap_or(""),
            &cfg.relays,
        )
    } else {
        build_mobile_pairing_url(
            app_url,
            &identity.room_id,
            &cap_ticket,
            &kem_pk_b64,
            &pair_psk_b64,
            &cfg.relays,
        )
    };

    let qr_matrix = qr::encode_qr_bytes(pairing_url.as_bytes()).ok();
    let qr_svg = qr_matrix.as_ref().map(qr::QrMatrix::to_svg);
    let qr_terminal = qr_matrix.as_ref().map(qr::QrMatrix::to_terminal_unicode);

    let mut out = json!({
        "ok": true,
        "proto": RELAY_PROTO_VERSION,
        "room_id": identity.room_id,
        "epoch": identity.epoch,
        "device_id": device_id,
        "role": role,
        "label": label,
        "expires_at_sec": exp_sec,
        "relays": cfg.relays,
        "pairing_url": pairing_url,
        "qr_svg": qr_svg,
        "qr_terminal": qr_terminal,
    });
    if let Some(node_id) = worker_node_id {
        out["worker_node_id"] = json!(node_id);
        out["worker_command"] = json!("nola worker --relay-stdin");
    }
    Ok(out)
}

/// Canonical Core command: `relay_pair_revoke`
pub fn cmd_relay_pair_revoke(store: &Store, args: &Value) -> Result<Value, (&'static str, String)> {
    if args.get("rotate_identity").and_then(Value::as_bool) == Some(true) {
        let fresh = rotate_desktop_identity(store).map_err(|e| ("storage_error", e))?;
        return Ok(json!({
            "ok": true,
            "rotated": true,
            "room_id": fresh.room_id,
            "epoch": fresh.epoch,
        }));
    }
    let device_id = args
        .get("device_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(("invalid_params", "device_id or rotate_identity=true is required".to_string()))?;
    let mut devices = load_paired_devices(store);
    let Some(dev) = devices.get_mut(device_id) else {
        return Err(("not_found", format!("unknown relay device '{device_id}'")));
    };
    dev.revoked = true;
    save_paired_devices(store, &devices).map_err(|e| ("storage_error", e))?;
    Ok(json!({
        "ok": true,
        "revoked": true,
        "device_id": device_id,
    }))
}

static ACTIVE_CLIENT_TUNNELS: OnceLock<Mutex<BTreeMap<String, Arc<local_proxy::RelayClientTunnel>>>> =
    OnceLock::new();

fn client_tunnels() -> &'static Mutex<BTreeMap<String, Arc<local_proxy::RelayClientTunnel>>> {
    ACTIVE_CLIENT_TUNNELS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Canonical Core command: `relay_client_start`
/// Starts an in-process loopback HTTP/SSE proxy backed by Rust Core `RelayClientTunnel`
/// so native iOS, Android, macOS, and CLI clients connect via standard HTTP to `127.0.0.1:<port>`.
pub fn cmd_relay_client_start(args: &Value) -> Result<Value, (&'static str, String)> {
    let pairing_url = args
        .get("pairing_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(("invalid_params", "pairing_url is required".to_string()))?;
    let parsed = parse_relay_pairing_url(pairing_url).map_err(|e| ("invalid_params", e))?;
    let bind_port = args.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
    let tunnel = local_proxy::RelayClientTunnel::start(parsed, bind_port)
        .map_err(|e| ("relay_connect_failed", e))?;
    let id = new_id();
    let info = tunnel.info_json(&id);
    client_tunnels()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, Arc::new(tunnel));
    Ok(info)
}

/// Canonical Core command: `relay_client_stop`
pub fn cmd_relay_client_stop(args: &Value) -> Result<Value, (&'static str, String)> {
    let mut map = client_tunnels().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = args.get("tunnel_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if let Some(tunnel) = map.remove(id) {
            tunnel.stop();
            return Ok(json!({ "ok": true, "stopped": true, "tunnel_id": id }));
        }
        return Err(("not_found", format!("unknown relay tunnel '{id}'")));
    }
    let count = map.len();
    for (_, tunnel) in std::mem::take(&mut *map) {
        tunnel.stop();
    }
    Ok(json!({ "ok": true, "stopped_count": count }))
}

pub fn default_tailcat_helper_path() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("NOLA_TAILCAT_HELPER") {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let exe_name = if cfg!(windows) { "nola-tailcat.exe" } else { "nola-tailcat" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(sibling) = exe.parent().map(|d| d.join(exe_name)) {
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    None
}
