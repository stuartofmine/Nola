// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-002 Distributed Relay & Hybrid Transport Core Module.
//! Single Source of Truth in Rust Core for relay identity, role-bound pairing tickets,
//! multi-homed desktop relay bridging, mobile path selection and worker failover.

mod blocks;
pub mod crypto;
pub mod desktop_bridge;
pub mod local_proxy;
pub mod nats_ws;
pub mod qr;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use nola_store::{db::StoreSnapshot, Store, StoreError, StoreTx, Vault};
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
pub const DEFAULT_RELAY_ACCOUNT_PORTAL_ORIGIN: &str = "https://account.nola.top";
pub const DEFAULT_RELAY_ACCOUNT_PORTAL_URL: &str = "https://account.nola.top/";
pub const OFFICIAL_RELAY_DAILY_LIMIT_BYTES: u64 = 100_000_000;
const KV_RELAY_CONFIG: &str = "relay:config:v1";
const KV_RELAY_DEVICES: &str = "relay:devices:v1";
const KV_RELAY_ACCOUNT: &str = "relay:account:v1";
const KV_RELAY_PENDING_LINKS: &str = "relay:pending_links:v1";
const KV_RELAY_TRAFFIC_DAILY: &str = "relay:traffic_daily:v1";
const KV_RELAY_LAST_SEEN: &str = "relay:last_seen:v1";
const VAULT_RELAY_IDENTITY: &str = "relay:desktop_identity:v1";
const KV_RELAY_IDENTITY_FALLBACK: &str = "relay:desktop_identity_fallback:v1";

// Classify both paired client URL forms without rewriting the signed request.
fn api_route(path: &str) -> Option<&str> {
    path.strip_prefix("/api/mobile/").or_else(|| path.strip_prefix("/api/"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayAccountBinding {
    pub room_id: String,
    pub linked_at_ms: i64,
    #[serde(default)]
    pub account_label: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RelayDailyTraffic {
    pub day_utc8: String,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
}

/// Computes the current Beijing Time (UTC+8) calendar date string (`YYYY-MM-DD`),
/// matching `account.nola.top`'s midnight UTC+8 quota reset boundary.
pub fn utc8_day_key(ts_ms: i64) -> String {
    let secs = ts_ms.div_euclid(1000).saturating_add(8 * 3600);
    let days = secs.div_euclid(86_400);
    // Howard Hinnant civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

pub fn load_daily_relay_traffic(store: &Store) -> RelayDailyTraffic {
    let today = utc8_day_key(now_ms());
    let stored: Option<RelayDailyTraffic> = store
        .get_kv(KV_RELAY_TRAFFIC_DAILY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok());
    match stored {
        Some(t) if t.day_utc8 == today => t,
        _ => RelayDailyTraffic {
            day_utc8: today,
            tx_bytes: 0,
            rx_bytes: 0,
        },
    }
}

pub fn record_daily_relay_traffic(store: &Store, tx_delta: u64, rx_delta: u64) -> RelayDailyTraffic {
    let today = utc8_day_key(now_ms());
    if tx_delta == 0 && rx_delta == 0 {
        return load_daily_relay_traffic(store);
    }
    let updated = store.with_write_tx(|tx| {
        let existing: Option<RelayDailyTraffic> = tx
            .get_kv(KV_RELAY_TRAFFIC_DAILY)?
            .and_then(|v| serde_json::from_value(v).ok());
        let mut current = match existing {
            Some(t) if t.day_utc8 == today => t,
            _ => RelayDailyTraffic {
                day_utc8: today.clone(),
                tx_bytes: 0,
                rx_bytes: 0,
            },
        };
        current.tx_bytes = current.tx_bytes.saturating_add(tx_delta);
        current.rx_bytes = current.rx_bytes.saturating_add(rx_delta);
        tx.set_kv(KV_RELAY_TRAFFIC_DAILY, &serde_json::to_value(&current)?)?;
        Ok(current)
    });
    updated.unwrap_or_else(|_| load_daily_relay_traffic(store))
}

pub fn load_relay_account_binding(store: &Store, current_room_id: &str) -> Option<RelayAccountBinding> {
    store
        .get_kv(KV_RELAY_ACCOUNT)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<RelayAccountBinding>(v).ok())
        .filter(|b| b.room_id == current_room_id)
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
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

fn is_retired_official_relay_url(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "wss://r1.relay.nola.top/ws"
            | "wss://r1.relay.nola.top:443/ws"
            | "wss://r3.relay.nola.top/ws"
            | "wss://r3.relay.nola.top:443/ws"
            | "wss://r4.relay.nola.top/ws"
            | "wss://r4.relay.nola.top:443/ws"
    )
}

fn is_official_public_relay_url(raw: &str) -> bool {
    url::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h == "relay.nola.top" || h.ends_with(".relay.nola.top"))
}

fn upgrade_retired_official_relays(relays: &[String]) -> Option<Vec<String>> {
    if !relays.is_empty()
        && relays.iter().all(|u| is_official_public_relay_url(u))
        && relays.iter().any(|u| is_retired_official_relay_url(u))
    {
        return Some(DEFAULT_PUBLIC_RELAYS.iter().map(|s| (*s).to_string()).collect());
    }
    None
}

pub fn load_relay_config(store: &Store) -> RelayConfig {
    let mut cfg: RelayConfig = store
        .get_kv(KV_RELAY_CONFIG)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    if let Ok(env_relays) = std::env::var("NOLA_RELAYS") {
        let trimmed = env_relays.trim();
        if !trimmed.is_empty() {
            let items: Vec<String> = trimmed
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            // Fail closed on invalid NOLA_RELAYS (e.g. mixed private + public relays)
            // instead of silently falling back to public relays and causing split-brain.
            match validate_relay_list(&items) {
                Ok(valid) => cfg.relays = valid,
                Err(_) => {
                    cfg.relays.clear();
                    cfg.enabled = false;
                    if cfg.app_url.trim().is_empty() {
                        cfg.app_url = DEFAULT_RELAY_APP_URL.to_string();
                    }
                    return cfg;
                }
            }
        }
    }
    if cfg.relays.is_empty() {
        cfg.relays = resolve_default_relays();
    } else if let Some(upgraded) = upgrade_retired_official_relays(&cfg.relays) {
        cfg.relays = upgraded;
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

// Status reads and the first invitation can race on a new installation. Use
// the same identity for both, including while a new room is being installed.
static IDENTITY_LOCK: Mutex<()> = Mutex::new(());

pub fn load_or_create_desktop_identity(store: &Store) -> Result<RelayDesktopIdentity, String> {
    let _guard = IDENTITY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    read_or_create_identity(store)
}

fn read_or_create_identity(store: &Store) -> Result<RelayDesktopIdentity, String> {
    if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
        if let Ok(Some(raw)) = vault.get_secret(VAULT_RELAY_IDENTITY) {
            if let Ok(id) = serde_json::from_str::<RelayDesktopIdentity>(&raw) {
                return Ok(id);
            }
        }
        let generated = RelayDesktopIdentity::generate(1)?;
        let serialized = serde_json::to_string(&generated).map_err(|e| e.to_string())?;
        vault.set_secret(VAULT_RELAY_IDENTITY, &serialized).map_err(|e| e.to_string())?;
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

type DeviceMap = BTreeMap<String, RelayPairedDevice>;

fn decode_devices(value: Option<Value>) -> Result<DeviceMap, StoreError> {
    Ok(value.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

pub(crate) fn worker_token_ids(view: &StoreSnapshot<'_>) -> Result<std::collections::BTreeSet<String>, StoreError> {
    Ok(decode_devices(view.get_kv(KV_RELAY_DEVICES)?)?.into_values()
        .filter_map(|d| d.worker_token_id).collect())
}

fn change_devices<T>(
    store: &Store,
    change: impl FnOnce(&StoreTx<'_>, &mut DeviceMap) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    store.with_write_tx(|tx| {
        let mut devices = decode_devices(tx.get_kv(KV_RELAY_DEVICES)?)?;
        let result = change(tx, &mut devices)?;
        tx.set_kv(KV_RELAY_DEVICES, &serde_json::to_value(&devices)?)?;
        Ok(result)
    })
}

/// Kept beside the device list: a sign of life is not a change of the devices.
pub(crate) fn note_device_seen(store: &Store, device_id: &str, at_ms: i64) {
    let _ = store.with_write_tx(|tx| {
        let devices = decode_devices(tx.get_kv(KV_RELAY_DEVICES)?)?;
        let mut seen = decode_last_seen(tx.get_kv(KV_RELAY_LAST_SEEN)?);
        seen.insert(device_id.to_owned(), at_ms);
        seen.retain(|id, _| devices.contains_key(id));
        tx.set_kv(KV_RELAY_LAST_SEEN, &serde_json::to_value(&seen)?)
    });
}

fn decode_last_seen(value: Option<Value>) -> BTreeMap<String, i64> {
    value.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn revoke_worker_access(tx: &StoreTx<'_>, device: &RelayPairedDevice) -> Result<(), StoreError> {
    if let Some(id) = &device.worker_token_id {
        crate::verify_runtime::pairing::revoke_token(tx, id, true)?;
    }
    Ok(())
}

pub fn rotate_desktop_identity(store: &Store) -> Result<RelayDesktopIdentity, String> {
    let _identity = IDENTITY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_epoch = read_or_create_identity(store)?.epoch;
    let fresh = RelayDesktopIdentity::generate(prev_epoch.saturating_add(1))?;
    let vault = Vault::open(resolve_vault_path_for_store(store)).ok();
    let _guard = crate::verify_runtime::verify_mutation_guard();
    change_devices(store, |tx, devices| {
        for device in devices.values() {
            revoke_worker_access(tx, device)?;
        }
        if let Some(vault) = vault {
            vault.set_secret(VAULT_RELAY_IDENTITY, &serde_json::to_string(&fresh)?)?;
        } else {
            tx.set_kv(KV_RELAY_IDENTITY_FALLBACK, &serde_json::to_value(&fresh)?)?;
        }
        let _ = tx.set_kv(KV_RELAY_ACCOUNT, &Value::Null);
        devices.clear();
        Ok(())
    }).map_err(|e| e.to_string())?;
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

fn encode_relays_param(relays: &[String]) -> String {
    // Older clients resolve "default" to the original port 443 nodes. Carry
    // the host's exact URLs using the existing explicit-list wire format.
    base64url_encode(relays.join(",").as_bytes())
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

fn validate_mobile_app_url(raw: &str) -> Result<(), String> {
    let url = url::Url::parse(raw).map_err(|_| "invalid mobile app URL")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.host_str().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty() || url.password().is_some()
        || url.fragment().is_some() || url.query().is_some()
        || raw.contains(['\\', ' ', '\n', '\r', '\t'])
    {
        return Err("mobile app URL must use HTTPS or loopback HTTP without credentials, query or fragment".into());
    }
    Ok(())
}

pub fn parse_relay_pairing_url(raw: &str) -> Result<ParsedRelayPairing, String> {
    let trimmed = raw.trim();
    if trimmed.len() > 8192 {
        return Err("relay pairing URL too long".into());
    }
    let (base, fragment) = trimmed
        .split_once('#')
        .ok_or_else(|| "relay pairing URL missing #fragment".to_string())?;
    let mut map = BTreeMap::new();
    for pair in fragment.split('&') {
        let (key, value) = pair.split_once('=').ok_or("invalid pairing parameter")?;
        if key.is_empty() || map.insert(key, value.to_owned()).is_some() {
            return Err("invalid or duplicate pairing parameter".into());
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
    match payload.role.as_str() {
        "mobile" if !map.contains_key("wt") => validate_mobile_app_url(base)?,
        "worker" if base == "nola-worker-relay://" && map.get("wt").is_some_and(|t| !t.is_empty()) => {}
        _ => return Err("pairing link does not match its device role".into()),
    }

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
            let validated = validate_relay_list(&items)?;
            upgrade_retired_official_relays(&validated).unwrap_or(validated)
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

/// Authoritative Rust Core parser for any pasted/scanned connection input across all clients:
/// classifies mobile relay invitations, worker relay invitations, server setup JSON envelopes,
/// and direct host URLs with identical bounds and cryptographic ticket validation.
pub fn parse_connection_input(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 32_768 {
        return json!({ "ok": false, "kind": "invalid", "error": "empty_or_too_large" });
    }
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let event = v.get("event").and_then(Value::as_str).unwrap_or("");
            let proto = v.get("protocol_version").and_then(Value::as_u64);
            let origin_raw = v.get("origin").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let token = v.get("access_token").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let host_id = v.get("host_id").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if matches!(event, "nola.server.connection" | "server.started")
                && proto == Some(1)
                && !token.is_empty()
                && !host_id.is_empty()
            {
                if let Ok(parsed) = url::Url::parse(origin_raw) {
                    if matches!(parsed.scheme(), "http" | "https")
                        && parsed.host_str().is_some()
                        && parsed.username().is_empty()
                        && parsed.password().is_none()
                        && parsed.query().is_none()
                        && parsed.fragment().is_none()
                    {
                        let origin = parsed.origin().ascii_serialization();
                        return json!({
                            "ok": true,
                            "kind": "server_setup",
                            "origin": origin,
                            "access_token": token,
                            "host_id": host_id,
                        });
                    }
                }
            }
        }
        return json!({ "ok": false, "kind": "invalid", "error": "invalid_server_setup" });
    }
    if trimmed.contains('#') {
        match parse_relay_pairing_url(trimmed) {
            Ok(parsed) => {
                let kind = if parsed.role == "worker" { "relay_worker" } else { "relay_mobile" };
                let logical_origin = format!("http://relay-{}.localhost", parsed.room_id);
                let invitation_number: String = parsed
                    .device_id
                    .chars()
                    .rev()
                    .take(6)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
                    .to_ascii_uppercase();
                return json!({
                    "ok": true,
                    "kind": kind,
                    "room_id": parsed.room_id,
                    "device_id": parsed.device_id,
                    "role": parsed.role,
                    "invitation_number": invitation_number,
                    "logical_origin": logical_origin,
                    "relays": parsed.relays,
                });
            }
            Err(err) => {
                return json!({ "ok": false, "kind": "invalid", "error": err });
            }
        }
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && (parsed.path().is_empty() || parsed.path() == "/")
        {
            return json!({
                "ok": true,
                "kind": "host_url",
                "origin": parsed.origin().ascii_serialization(),
            });
        }
    }
    json!({ "ok": false, "kind": "invalid", "error": "unrecognized_connection_input" })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingAccountLink {
    room_id: String,
    expires_sec: i64,
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

// This proof authorizes account enrollment only. Never sign caller-supplied
// bytes or include pairing material. The account service enforces one use.
// Pending nonces are persisted in SQLite KV so host restarts mid-OAuth never lose state.
pub(crate) fn account_link_proof(
    store: &Store,
    mode: Option<&str>,
    return_url: Option<&str>,
) -> Result<Value, String> {
    let identity = load_or_create_desktop_identity(store)?;
    let room = identity.room_id.as_str();
    let now_sec = now_ms() / 1000;
    let expires = now_sec + 900;
    let nonce = base64url_encode(&random_bytes::<32>()?);
    let payload = format!("nola-account-link-v2\naccount.nola.top\n{room}\n{expires}\n{nonce}");
    let signature = identity.sign_keypair()?.sign(payload.as_bytes());
    let signature = base64url_encode(signature.as_ref());
    let proof = format!("{room}.{expires}.{nonce}.{signature}");

    store
        .with_write_tx(|tx| {
            let mut map: BTreeMap<String, PendingAccountLink> = tx
                .get_kv(KV_RELAY_PENDING_LINKS)?
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            map.retain(|_, entry| entry.expires_sec > now_sec);
            while map.len() >= 64 {
                if let Some(oldest) = map.iter().min_by_key(|(_, entry)| entry.expires_sec).map(|(nonce, _)| nonce.clone()) {
                    map.remove(&oldest);
                } else {
                    break;
                }
            }
            map.insert(
                nonce.clone(),
                PendingAccountLink {
                    room_id: room.to_string(),
                    expires_sec: expires + 300,
                },
            );
            tx.set_kv(KV_RELAY_PENDING_LINKS, &serde_json::to_value(&map)?)?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;

    let link_mode = match mode.map(str::trim) {
        Some("web") => "web",
        Some("tab") => "tab",
        _ => "mac",
    };
    // Two launches into the same browser tab must each load the portal.
    // Changing only the fragment skips document startup and reuses the previous
    // enrollment. The navigation id is unrelated to the proof or its nonce.
    let open_id = new_id();
    let ret_query = crate::signin_page::loopback_address(return_url)
        .map(|u| format!("&ret={}", percent_encode_query_component(&u)))
        .unwrap_or_default();
    let authorize_url = format!(
        "{DEFAULT_RELAY_ACCOUNT_PORTAL_URL}?open={open_id}{ret_query}#{link_mode}={}",
        percent_encode_query_component(&proof)
    );
    Ok(json!({
        "proof": proof,
        "nonce": nonce,
        "expires_at_sec": expires,
        "portal_origin": DEFAULT_RELAY_ACCOUNT_PORTAL_ORIGIN,
        "authorize_url": authorize_url,
    }))
}

/// What the account page sends back: `nola-account://linked/<nonce>?label=…` to an app,
/// `account_nonce` and `account_label` on a loopback address to a browser or a terminal.
fn read_account_callback(raw: &str) -> Option<(bool, String, Option<String>)> {
    let url = url::Url::parse(raw.trim()).ok().filter(|_| raw.len() <= 2048)?;
    let value = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    if url.scheme() == "nola-account" {
        let linked = match url.host_str()? { "linked" => true, "cancel" => false, _ => return None };
        return Some((linked, url.path().trim_matches('/').to_owned(), value("label")));
    }
    // Who refuses comes back without a nonce.
    crate::signin_page::loopback_address(Some(raw)).map(|_| value("account_nonce").map_or_else(|| (false, String::new(), None), |nonce| (true, nonce, value("account_label"))))
}

/// Takes `callback`, or `nonce` and `account_label` as the page of a popup posts them.
/// Only a request that this host made counts, and only once. Returns whether the person agreed.
pub(crate) fn complete_account_link(store: &Store, body: &Value) -> Result<bool, (&'static str, String)> {
    let unknown = || ("invalid_params", "no matching pending account link request".to_owned());
    let (agreed, nonce, label) = match body["callback"].as_str() {
        Some(raw) => read_account_callback(raw).ok_or_else(unknown)?,
        None => (true, body["nonce"].as_str().unwrap_or_default().trim().to_owned(), body["account_label"].as_str().map(str::to_owned)),
    };
    let identity = load_or_create_desktop_identity(store).map_err(|e| ("internal_error", e))?;
    let binding = RelayAccountBinding {
        room_id: identity.room_id,
        linked_at_ms: now_ms(),
        account_label: label.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)),
    };
    let now_sec = now_ms() / 1000;
    let known = store.with_write_tx(|tx| {
        let mut map: BTreeMap<String, PendingAccountLink> = tx.get_kv(KV_RELAY_PENDING_LINKS)?
            .and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        map.retain(|_, entry| entry.expires_sec > now_sec);
        let known = map.remove(&nonce).is_some_and(|entry| entry.room_id == binding.room_id);
        tx.set_kv(KV_RELAY_PENDING_LINKS, &serde_json::to_value(&map)?)?;
        if known && agreed { tx.set_kv(KV_RELAY_ACCOUNT, &serde_json::to_value(&binding)?)?; }
        Ok(known)
    }).map_err(|e| ("storage_error", e.to_string()))?;
    if known || !agreed { Ok(agreed) } else { Err(unknown()) }
}

pub(crate) fn clear_account_link(store: &Store) -> Result<(), (&'static str, String)> {
    store
        .set_kv(KV_RELAY_ACCOUNT, &Value::Null)
        .map_err(|e| ("storage_error", e.to_string()))
}

pub fn relay_traffic_json(daily: &RelayDailyTraffic, session_tx: u64, session_rx: u64) -> Value {
    let total = daily.tx_bytes.saturating_add(daily.rx_bytes);
    let ratio = (total as f64 / OFFICIAL_RELAY_DAILY_LIMIT_BYTES as f64).clamp(0.0, 1.0);
    let severity = if ratio >= 0.95 {
        "critical"
    } else if ratio >= 0.80 {
        "warning"
    } else {
        "normal"
    };
    json!({
        "day_utc8": daily.day_utc8,
        "today_tx_bytes": daily.tx_bytes,
        "today_rx_bytes": daily.rx_bytes,
        "today_total_bytes": total,
        "session_tx_bytes": session_tx,
        "session_rx_bytes": session_rx,
        "official_daily_limit_bytes": OFFICIAL_RELAY_DAILY_LIMIT_BYTES,
        "usage_ratio": ratio,
        "severity": severity,
    })
}

/// Canonical Core command: `relay_status`
pub fn cmd_relay_status(store: &Store, live_health: Option<Vec<Value>>) -> Result<Value, (&'static str, String)> {
    let cfg = load_relay_config(store);
    let id = load_or_create_desktop_identity(store).map_err(|e| ("internal_error", e))?;
    let devices = store.get_kv(KV_RELAY_DEVICES).and_then(decode_devices)
        .map_err(|e| ("storage_error", e.to_string()))?;
    let last_seen = decode_last_seen(store.get_kv(KV_RELAY_LAST_SEEN).ok().flatten());
    let binding = load_relay_account_binding(store, &id.room_id);
    let daily_traffic = load_daily_relay_traffic(store);
    let using_official_relays =
        !cfg.relays.is_empty() && cfg.relays.iter().all(|u| is_official_public_relay_url(u));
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
                "last_seen_ms": last_seen.get(&d.device_id).copied().unwrap_or_default().max(d.last_seen_ms),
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
        "default_relays": DEFAULT_PUBLIC_RELAYS,
        "using_official_relays": using_official_relays,
        "app_url": cfg.app_url,
        "relay_health": live_health.unwrap_or_default(),
        "paired_devices": device_list,
        "account": {
            "linked": binding.is_some(),
            "room_id": id.room_id,
            "linked_at_ms": binding.as_ref().map(|b| b.linked_at_ms),
            "account_label": binding.as_ref().and_then(|b| b.account_label.clone()),
            "portal_origin": DEFAULT_RELAY_ACCOUNT_PORTAL_ORIGIN,
            "portal_url": DEFAULT_RELAY_ACCOUNT_PORTAL_URL,
        },
        "traffic": relay_traffic_json(&daily_traffic, 0, 0),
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
            validate_mobile_app_url(trimmed).map_err(|e| ("invalid_params", e))?;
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
    // A delegated runner needs the direct TLS challenge and credential envelope.
    // Reject unsupported scopes before enabling relay or creating any credentials.
    let worker_model_source = match (role.as_str(), args.get("model_source")) {
        ("worker", Some(source)) => match source.as_str().map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("host") => "host",
            Some(s) if s.eq_ignore_ascii_case("worker") => "worker",
            _ => return Err((
                "invalid_params",
                "Relay workers support host or worker models. Use direct TLS pairing for delegated models.".into(),
            )),
        },
        _ => "host",
    };
    let mut cfg = load_relay_config(store);
    let app_url = args
        .get("app_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.app_url);

    if role == "mobile" {
        validate_mobile_app_url(app_url).map_err(|e| ("invalid_params", e))?;
    }
    let auto_enable = args.get("auto_enable").and_then(Value::as_bool).unwrap_or(true);
    let mut auto_enabled = false;
    if !cfg.enabled && auto_enable {
        cfg.enabled = true;
        auto_enabled = true;
    }
    let identity_guard = IDENTITY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let identity = read_or_create_identity(store).map_err(|e| ("internal_error", e))?;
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
    let mut worker_record = None;
    let mut worker_node_id: Option<String> = None;
    let mut worker_os_resolved: Option<String> = None;
    let mut worker_caps_resolved: Vec<String> = Vec::new();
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
            .unwrap_or("auto");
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
        // The v2 relay token format stores host as an absent secure_source.
        let secure_source = (worker_model_source == "worker").then(|| "worker".to_string());
        let (tok, rec) = crate::verify_runtime::prepare_scoped_worker_token(node_id, os, allowed_caps, secure_source)?;
        worker_token_plain = Some(tok);
        worker_node_id = Some(rec.node_id.clone());
        worker_os_resolved = Some(rec.os.clone());
        worker_caps_resolved = rec.allowed_caps.clone();
        worker_record = Some(rec);
    }

    change_devices(store, |tx, devices| {
        if auto_enabled {
            tx.set_kv(KV_RELAY_CONFIG, &serde_json::to_value(&cfg)?)?;
        }
        if let Some(record) = &worker_record {
            tx.put_module_record(crate::verify_runtime::KIND_VERIFY_WORKER_TOKEN, &record.token_id, record)?;
        }
        devices.insert(device_id.clone(), RelayPairedDevice {
            device_id: device_id.clone(),
            role: role.clone(),
            label: label.clone(),
            epoch: identity.epoch,
            exp_sec,
            created_at_ms: now_ms(),
            pair_psk_b64: pair_psk_b64.clone(),
            peer_kem_pk_b64: None,
            worker_token_id: worker_record.map(|record| record.token_id),
            worker_node_id: worker_node_id.clone(),
            revoked: false,
            last_seen_ms: 0,
        });
        Ok(())
    }).map_err(|e| ("storage_error", e.to_string()))?;
    drop(identity_guard);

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
        "enabled": cfg.enabled,
        "auto_enabled": auto_enabled,
        "pairing_url": pairing_url,
        "qr_svg": qr_svg,
        "qr_terminal": qr_terminal,
    });
    if let Some(node_id) = worker_node_id {
        let escaped_posix = pairing_url.replace('\'', "'\\''");
        let escaped_ps = pairing_url.replace('\'', "''");
        let mut flags = format!("--model-source {worker_model_source}");
        let mut ps_flags = flags.clone();
        for cap in &worker_caps_resolved {
            if cap.bytes().all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c)) {
                flags.push_str(&format!(" --cap {cap}"));
                ps_flags.push_str(&format!(" --cap {cap}"));
            } else {
                let posix = cap.replace('\'', "'\\''");
                let ps = cap.replace(['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'], "''");
                flags.push_str(&format!(" --cap '{posix}'"));
                ps_flags.push_str(&format!(" --cap '{ps}'"));
            }
        }
        out["worker_node_id"] = json!(node_id);
        out["worker_os"] = json!(worker_os_resolved.unwrap_or_else(|| "auto".to_string()));
        out["worker_caps"] = json!(worker_caps_resolved);
        out["worker_model_source"] = json!(worker_model_source);
        out["worker_command"] = json!(format!("nola worker --relay-stdin {flags}"));
        out["worker_posix_command"] = json!(format!("printf '%s\\n' '{escaped_posix}' | nola worker --relay-stdin {flags}"));
        out["worker_powershell_command"] = json!(format!("'{escaped_ps}' | nola worker --relay-stdin {ps_flags}"));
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
    let _guard = crate::verify_runtime::verify_mutation_guard();
    let found = change_devices(store, |tx, devices| {
        let Some(device) = devices.get_mut(device_id) else { return Ok(false); };
        revoke_worker_access(tx, device)?;
        device.revoked = true;
        Ok(true)
    }).map_err(|e| ("storage_error", e.to_string()))?;
    if !found {
        return Err(("not_found", format!("unknown relay device '{device_id}'")));
    }
    Ok(json!({
        "ok": true,
        "revoked": true,
        "device_id": device_id,
    }))
}

// Multiple native profiles may share one process. Neither a room/device label
// nor a saved command receipt is sufficient to claim another profile's proxy.
struct ActiveClient {
    owner: Option<PathBuf>,
    tunnel: local_proxy::RelayClientTunnel,
}

fn client_tunnels() -> &'static Mutex<BTreeMap<String, ActiveClient>> {
    static CLIENTS: OnceLock<Mutex<BTreeMap<String, ActiveClient>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(crate) fn client_tunnel_info(store: &Store, id: &str) -> Option<Value> {
    let owner = crate::config::resolve_vault_path_for_store(store);
    client_tunnels().lock().unwrap_or_else(|e| e.into_inner())
        .get(id)
        .filter(|client| client.owner.as_ref() == Some(&owner))
        .map(|client| client.tunnel.info_json(id))
}

// Directory, settings and live reads may all wake a cold tunnel. Serialize
// only starts for this profile and peer; never hold the registry over I/O.
// A waiter still checks the *whole* invitation before reusing a tunnel.
fn client_start_gate(owner: &Option<PathBuf>, pairing: &ParsedRelayPairing) -> Arc<Mutex<()>> {
    type Gates = BTreeMap<(Option<PathBuf>, String, String), Weak<Mutex<()>>>;
    static STARTS: OnceLock<Mutex<Gates>> = OnceLock::new();
    let mut gates = STARTS.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    gates.retain(|_, gate| gate.strong_count() != 0);
    let key = (owner.clone(), pairing.room_id.clone(), pairing.device_id.clone());
    if let Some(current) = gates.get(&key).and_then(Weak::upgrade) {
        return current;
    }
    let gate = Arc::new(Mutex::new(()));
    gates.insert(key, Arc::downgrade(&gate));
    gate
}

pub(crate) fn start_client(store: Option<&Store>, args: &Value) -> Result<Value, (&'static str, String)> {
    let pairing_url = args
        .get("pairing_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(("invalid_params", "pairing_url is required".to_string()))?;
    let parsed = parse_relay_pairing_url(pairing_url).map_err(|e| ("invalid_params", e))?;
    if parsed.role != "mobile" {
        return Err(("invalid_params", "mobile pairing required".into()));
    }
    let bind_port = u16::try_from(args.get("port").and_then(Value::as_u64).unwrap_or(0))
        .map_err(|_| ("invalid_params", "invalid relay client port".to_string()))?;
    let owner = store.map(crate::config::resolve_vault_path_for_store);
    let gate = (bind_port == 0).then(|| client_start_gate(&owner, &parsed));
    let _starting = gate.as_ref().map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner()));
    if bind_port == 0 {
        let mut map = client_tunnels().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((id, client)) = map.iter().find(|(_, client)| {
            client.owner == owner && client.tunnel.session.pairing == parsed
        }) {
            if client.tunnel.is_alive() {
                return Ok(client.tunnel.info_json(id));
            }
            let stale = id.clone();
            if let Some(client) = map.remove(&stale) {
                client.tunnel.stop();
            }
        }
    }
    let tunnel = match store {
        Some(store) => {
            let vault = crate::config::open_vault_for_store(store).map_err(|e| ("storage_error", e))?;
            local_proxy::RelayClientTunnel::start_in(parsed, bind_port, &vault)
        }
        None => local_proxy::RelayClientTunnel::start(parsed, bind_port),
    }.map_err(|e| ("relay_connect_failed", e))?;
    let id = new_id();
    let info = tunnel.info_json(&id);
    client_tunnels()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, ActiveClient { owner, tunnel });
    Ok(info)
}

pub(crate) fn stop_client(store: Option<&Store>, args: &Value) -> Result<Value, (&'static str, String)> {
    let owner = store.map(crate::config::resolve_vault_path_for_store);
    let mut map = client_tunnels().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = args.get("tunnel_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if map.get(id).is_some_and(|client| client.owner == owner) {
            if let Some(client) = map.remove(id) {
                client.tunnel.stop();
                return Ok(json!({ "ok": true, "stopped": true, "tunnel_id": id }));
            }
        }
        return Err(("not_found", format!("unknown relay tunnel '{id}'")));
    }
    let before = map.len();
    map.retain(|_, client| {
        if client.owner != owner {
            return true;
        }
        client.tunnel.stop();
        false
    });
    Ok(json!({ "ok": true, "stopped_count": before - map.len() }))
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
