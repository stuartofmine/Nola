// SPDX-License-Identifier: AGPL-3.0-only
//! Native IM Gateway for Nola v2 (no public IP / webhook required):
//! - Access control & one-time pairing codes (`deny-by-default` DM guard)
//! - Telegram Bot API long-polling (`getUpdates`) with throttled streaming `editMessageText`
//! - Feishu / Lark official WebSocket long connection (`pbbp2.Frame` protobuf over RFC 6455 WS)
//!   with admission-aware ACK, `tenant_access_token` caching, and CardKit v1 streaming cards
//! - Personal WeChat official Tencent iLink Bot API (QR code login, `getupdates` long-polling,
//!   persistent `context_token`, and `sendmessage`)

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use nola_engine::{AgentEngine, AgentEvent, AgentRunConfig, ForceToolSet, ModelCaller};
use nola_store::{db::StoreTx, Store, StoreError, Vault, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{SandboxMode, ToolContext};
use nola_types::locale::text_column;
use nola_types::commands::{find_slash_command, slash_commands, MESSAGES};
use nola_types::{
    new_id, now_ms, FrozenSystemBlock, HostCapabilities, MediaAttachment, MessagingChannel,
    ModelProtocol, ModelRouteConfig, ResourceEffect, ResourceOperation,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::automations_messaging::{
    resolve_channel_secret, CANONICAL_CHANNEL_SECRET_PREFIX, KIND_MESSAGING,
};

pub const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";
pub const DEFAULT_FEISHU_DOMAIN: &str = "https://open.feishu.cn";
pub const DEFAULT_LARK_DOMAIN: &str = "https://open.larksuite.com";
pub const DEFAULT_WEIXIN_ILINK_BASE: &str = "https://ilinkai.weixin.qq.com";

const IM_CONFIG_KV_PREFIX: &str = "im_channel_config:";
const IM_PAIRING_KV_PREFIX: &str = "im_pairing_codes:";
const IM_BINDING_KV_PREFIX: &str = "im_thread_binding:";
const WEIXIN_BUF_KV_PREFIX: &str = "weixin_ilink_buf:";
const WEIXIN_CTX_KV_PREFIX: &str = "weixin_ilink_ctx:";
const IM_SEEN_MSGS_KV_PREFIX: &str = "im_seen_msgs:";
const MAX_IM_SEEN_MSGS: usize = 512;
const PAIRING_TTL_MS: i64 = 3_600_000; // 1 hour
const MAX_PENDING_PAIRINGS: usize = 32;
const STREAM_EDIT_INTERVAL_MS: u64 = 650;
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_FEISHU_FRAGMENTS: usize = 64;
const MAX_FEISHU_FRAG_ENTRIES: usize = 64;
const FEISHU_FRAG_TTL: Duration = Duration::from_secs(60);
const MAX_CONCURRENT_IM_TURNS: usize = 16;

/// Keep the two ingress quotas independent, so a slow webhook cannot starve Lark.
pub enum ImIngress { Feishu, Webhook }

struct ImTurnGuard(&'static AtomicUsize);

impl Drop for ImTurnGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Release); }
}

impl ImIngress {
    /// Reserve a live worker before committing a receipt. Send it the work after
    /// commit, or drop the sender to release the reservation on error or replay.
    pub fn prepare<T: Send + 'static>(
        self, run: impl FnOnce(T) -> Result<(), String> + Send + 'static,
    ) -> std::io::Result<Option<std::sync::mpsc::Sender<T>>> {
        static FEISHU: AtomicUsize = AtomicUsize::new(0);
        static WEBHOOK: AtomicUsize = AtomicUsize::new(0);
        let (active, name) = match self {
            Self::Feishu => (&FEISHU, "nola-feishu-turn"),
            Self::Webhook => (&WEBHOOK, "nola-webhook-turn"),
        };
        if active.try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            (count < MAX_CONCURRENT_IM_TURNS).then_some(count + 1)
        }).is_err() { return Ok(None); }

        let guard = ImTurnGuard(active);
        let (start, ready) = std::sync::mpsc::channel();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            let _guard = guard;
            if let Ok(work) = ready.recv() {
                // Provider errors can contain webhook tokens and private message text.
                if run(work).is_err() { eprintln!("[nola-im] {name} failed"); }
            }
        })?;
        Ok(Some(start))
    }
}

// ----------------------------------------------------------------------------
// Shared HTTP, URL, KV, Environment, JSON, and Media Helpers
// ----------------------------------------------------------------------------

fn im_http_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().and_then(|v| {
        let t = v.trim();
        (!t.is_empty()).then(|| t.to_string())
    })
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn load_kv_json<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Option<T> {
    store.get_kv(key).ok().flatten().and_then(|v| serde_json::from_value(v).ok())
}

fn save_kv_json<T: Serialize>(store: &Store, key: &str, val: &T) -> Result<(), String> {
    let v = serde_json::to_value(val).map_err(|e| e.to_string())?;
    store.set_kv(key, &v).map_err(|e| e.to_string())
}

fn first_str<'a>(v: &'a Value, paths: &[&str]) -> Option<&'a str> {
    paths.iter().find_map(|p| {
        let val = if p.starts_with('/') { v.pointer(p) } else { v.get(*p) };
        val.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
    })
}

fn val_id_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(ToString::to_string)))
}

fn read_bounded_bytes(resp: &mut reqwest::blocking::Response, max_bytes: usize) -> Option<Vec<u8>> {
    if !resp.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    resp.by_ref().take((max_bytes + 1) as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= max_bytes).then_some(bytes)
}

fn image_download_failed_notice(store: &Store, channel: &MessagingChannel, thread_id: &str) -> &'static str {
    let binding = load_im_thread_binding(store, &channel.id, thread_id);
    im_image_download_failed_text(resolve_im_locale(binding.as_ref(), &channel.kind))
}

fn parse_http_url_no_creds(raw: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("unsupported url scheme".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("embedded credentials are not allowed".into());
    }
    Ok(parsed)
}

fn is_safe_path_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains("..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

fn is_safe_telegram_file_path(path: &str) -> bool {
    let t = path.trim();
    !t.is_empty()
        && !t.starts_with('/')
        && !["..", "\\", "@", "://", "?", "#"].iter().any(|bad| t.contains(bad))
        && !t.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(parsed) = parse_http_url_no_creds(raw) else {
        return false;
    };
    match parsed.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

fn validate_weixin_url_origin(
    raw: &str,
    saved_base_url: Option<&str>,
) -> Result<(Url, Option<(String, Vec<std::net::SocketAddr>)>), String> {
    let parsed = parse_http_url_no_creds(raw)?;
    if let Some(saved_raw) = saved_base_url.map(str::trim).filter(|s| !s.is_empty()) {
        if is_loopback_http_url(saved_raw) {
            if let Ok(saved) = Url::parse(saved_raw) {
                if parsed.scheme() == saved.scheme()
                    && parsed.host_str() == saved.host_str()
                    && parsed.port_or_known_default() == saved.port_or_known_default()
                {
                    return Ok((parsed, None));
                }
            }
        }
    }
    let (validated, host, addrs) = nola_tools::web::resolve_and_validate_public_url(raw)?;
    Ok((validated, Some((host, addrs))))
}

fn weixin_pinned_client(
    fallback: &reqwest::blocking::Client,
    pin: Option<(String, Vec<std::net::SocketAddr>)>,
    timeout_secs: u64,
) -> Result<reqwest::blocking::Client, String> {
    let Some((host, addrs)) = pin else {
        return Ok(fallback.clone());
    };
    reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout_secs))
        .resolve_to_addrs(&host, &addrs)
        .build()
        .map_err(|e| format!("failed to build DNS-pinned weixin media client: {e}"))
}

fn truncate_upstream_error(raw: &str) -> String {
    truncate_preview(raw, 160)
}

// ----------------------------------------------------------------------------
// Pure-Rust AES-128-ECB + PKCS#7, RFC 1321 MD5, and multipart/form-data builder
// (Zero extra Cargo dependencies to preserve `--locked` builds.)
// ----------------------------------------------------------------------------

const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

const AES_RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
const AES_SHIFT_PERM: [usize; 16] = [0, 5, 10, 15, 4, 9, 14, 3, 8, 13, 2, 7, 12, 1, 6, 11];
const AES_INV_SHIFT_PERM: [usize; 16] = [0, 13, 10, 7, 4, 1, 14, 11, 8, 5, 2, 15, 12, 9, 6, 3];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 { p ^= a; }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 { a ^= 0x1b; }
        b >>= 1;
    }
    p
}

fn aes128_expand_key(key: &[u8; 16]) -> [[u8; 16]; 11] {
    let mut w = [[0u8; 4]; 44];
    for i in 0..4 {
        w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
    }
    for i in 4..44 {
        let mut temp = w[i - 1];
        if i % 4 == 0 {
            temp = [
                AES_SBOX[temp[1] as usize] ^ AES_RCON[i / 4 - 1],
                AES_SBOX[temp[2] as usize],
                AES_SBOX[temp[3] as usize],
                AES_SBOX[temp[0] as usize],
            ];
        }
        for j in 0..4 { w[i][j] = w[i - 4][j] ^ temp[j]; }
    }
    let mut rks = [[0u8; 16]; 11];
    for r in 0..11 {
        for c in 0..4 { rks[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]); }
    }
    rks
}

fn aes_xor_rk(s: &mut [u8; 16], rk: &[u8; 16]) {
    for i in 0..16 { s[i] ^= rk[i]; }
}

fn aes_permute(s: &mut [u8; 16], perm: &[usize; 16]) {
    let t = *s;
    for i in 0..16 { s[i] = t[perm[i]]; }
}

fn aes128_encrypt_block(block: &[u8; 16], rks: &[[u8; 16]; 11]) -> [u8; 16] {
    let mut s = *block;
    aes_xor_rk(&mut s, &rks[0]);
    for round in 1..=10 {
        for b in &mut s { *b = AES_SBOX[*b as usize]; }
        aes_permute(&mut s, &AES_SHIFT_PERM);
        if round < 10 {
            for c in 0..4 {
                let i = 4 * c;
                let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                s[i] = gf_mul(a0, 2) ^ gf_mul(a1, 3) ^ a2 ^ a3;
                s[i + 1] = a0 ^ gf_mul(a1, 2) ^ gf_mul(a2, 3) ^ a3;
                s[i + 2] = a0 ^ a1 ^ gf_mul(a2, 2) ^ gf_mul(a3, 3);
                s[i + 3] = gf_mul(a0, 3) ^ a1 ^ a2 ^ gf_mul(a3, 2);
            }
        }
        aes_xor_rk(&mut s, &rks[round]);
    }
    s
}

fn aes128_decrypt_block(block: &[u8; 16], rks: &[[u8; 16]; 11]) -> [u8; 16] {
    let mut s = *block;
    aes_xor_rk(&mut s, &rks[10]);
    for round in (0..10).rev() {
        aes_permute(&mut s, &AES_INV_SHIFT_PERM);
        for b in &mut s { *b = AES_INV_SBOX[*b as usize]; }
        aes_xor_rk(&mut s, &rks[round]);
        if round > 0 {
            for c in 0..4 {
                let i = 4 * c;
                let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                s[i] = gf_mul(a0, 14) ^ gf_mul(a1, 11) ^ gf_mul(a2, 13) ^ gf_mul(a3, 9);
                s[i + 1] = gf_mul(a0, 9) ^ gf_mul(a1, 14) ^ gf_mul(a2, 11) ^ gf_mul(a3, 13);
                s[i + 2] = gf_mul(a0, 13) ^ gf_mul(a1, 9) ^ gf_mul(a2, 14) ^ gf_mul(a3, 11);
                s[i + 3] = gf_mul(a0, 11) ^ gf_mul(a1, 13) ^ gf_mul(a2, 9) ^ gf_mul(a3, 14);
            }
        }
    }
    s
}

pub fn aes128_ecb_pkcs7_encrypt(plain: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let rks = aes128_expand_key(key);
    let pad_len = 16 - (plain.len() % 16);
    let mut padded = Vec::with_capacity(plain.len() + pad_len);
    padded.extend_from_slice(plain);
    padded.resize(plain.len() + pad_len, pad_len as u8);
    let mut out = Vec::with_capacity(padded.len());
    for chunk in padded.chunks_exact(16) {
        out.extend_from_slice(&aes128_encrypt_block(chunk.try_into().unwrap(), &rks));
    }
    out
}

pub fn aes128_ecb_pkcs7_decrypt(cipher: &[u8], key: &[u8; 16]) -> Result<Vec<u8>, String> {
    if cipher.is_empty() || cipher.len() % 16 != 0 {
        return Err("invalid AES-128-ECB ciphertext length".into());
    }
    let rks = aes128_expand_key(key);
    let mut out = Vec::with_capacity(cipher.len());
    for chunk in cipher.chunks_exact(16) {
        out.extend_from_slice(&aes128_decrypt_block(chunk.try_into().unwrap(), &rks));
    }
    let pad_len = *out.last().unwrap_or(&0) as usize;
    if pad_len == 0 || pad_len > 16 || pad_len > out.len() {
        return Err("invalid PKCS#7 padding".into());
    }
    if !out[out.len() - pad_len..].iter().all(|&b| b as usize == pad_len) {
        return Err("corrupted PKCS#7 padding".into());
    }
    out.truncate(out.len() - pad_len);
    Ok(out)
}

fn decode_hex_key16(raw: &[u8]) -> Option<[u8; 16]> {
    (raw.len() == 32 && raw.iter().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex::decode(raw).ok().and_then(|b| b.try_into().ok()))
        .flatten()
}

fn decode_weixin_aes_key(raw: &str) -> Option<[u8; 16]> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(k) = decode_hex_key16(trimmed.as_bytes()) {
        return Some(k);
    }
    let decoded = BASE64.decode(trimmed).ok()?;
    decoded.as_slice().try_into().ok().or_else(|| decode_hex_key16(&decoded))
}

fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d; d = c; c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a); b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c); d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    for (i, w) in [a0, b0, c0, d0].iter().enumerate() {
        digest[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    hex::encode(digest)
}

fn build_multipart_form_data(
    fields: &[(&str, &str)],
    file_field: &str,
    filename: &str,
    mime_type: &str,
    file_bytes: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("----NolaBoundary{}", new_id().replace('-', ""));
    let safe_name: String = filename.chars().filter(|&c| !matches!(c, '\r' | '\n' | '"')).collect();
    let safe_name = if safe_name.is_empty() { "image.png" } else { &safe_name };
    let mut body = Vec::with_capacity(file_bytes.len() + 512);
    for (k, v) in fields {
        let _ = write!(body, "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
    }
    let _ = write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{safe_name}\"\r\nContent-Type: {mime_type}\r\n\r\n"
    );
    body.extend_from_slice(file_bytes);
    let _ = write!(body, "\r\n--{boundary}--\r\n");
    (format!("multipart/form-data; boundary={boundary}"), body)
}

// ============================================================================
// 1. Channel Extended Config & Deny-by-Default Access Control / Pairing
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImChannelConfig {
    #[serde(default)]
    pub allowed_users: Vec<String>,
    #[serde(default)]
    pub open_dm: bool,
    #[serde(default)]
    pub telegram_api_base: Option<String>,
    #[serde(default)]
    pub feishu_app_id: Option<String>,
    #[serde(default)]
    pub feishu_domain: Option<String>,
    #[serde(default)]
    pub weixin_base_url: Option<String>,
    #[serde(default)]
    pub weixin_account_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCodeRecord {
    pub code: String,
    pub sender_id: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImAccessDecision {
    Allowed,
    PairingRequired { code: String },
}

pub fn load_im_channel_config(store: &Store, channel_id: &str) -> ImChannelConfig {
    load_kv_json(store, &format!("{IM_CONFIG_KV_PREFIX}{channel_id}")).unwrap_or_default()
}

pub fn save_im_channel_config(store: &Store, channel_id: &str, cfg: &ImChannelConfig) -> Result<(), String> {
    save_kv_json(store, &format!("{IM_CONFIG_KV_PREFIX}{channel_id}"), cfg)
}

fn read_channel_config(
    view: &nola_store::db::StoreSnapshot<'_>, id: &str,
) -> Result<ImChannelConfig, nola_store::StoreError> {
    Ok(view.get_kv(&format!("{IM_CONFIG_KV_PREFIX}{id}"))?
        .map(serde_json::from_value).transpose()?.unwrap_or_default())
}

fn read_pairings(
    view: &nola_store::db::StoreSnapshot<'_>, id: &str,
) -> Result<Vec<PairingCodeRecord>, nola_store::StoreError> {
    let now = now_ms();
    let mut items: Vec<PairingCodeRecord> = view.get_kv(&format!("{IM_PAIRING_KV_PREFIX}{id}"))?
        .map(serde_json::from_value).transpose()?.unwrap_or_default();
    items.retain(|record| record.expires_at_ms > now);
    Ok(items)
}

/// Remove credentials and the channel's authorization state together with its
/// registration. A later connection using the same ID must pair its own senders.
pub fn remove_messaging_channel(
    store: &Store, vault: &Vault, id: &str,
) -> Result<bool, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        if !tx.delete_module_record(KIND_MESSAGING, id)? { return Ok(false); }
        tx.delete_kv(&format!("{IM_CONFIG_KV_PREFIX}{id}"))?;
        tx.delete_kv(&format!("{IM_PAIRING_KV_PREFIX}{id}"))?;
        let keys = crate::automations_messaging::channel_secret_vault_keys(id);
        vault.delete_secrets(keys.iter().map(String::as_str))?;
        Ok(true)
    })
}

fn require_channel(
    view: &nola_store::db::StoreSnapshot<'_>, id: &str,
) -> Result<(), nola_store::StoreError> {
    if view.get_module_record::<Value>(KIND_MESSAGING, id)?.is_none() {
        return Err(nola_store::StoreError::Conflict("channel_not_found".into()));
    }
    Ok(())
}

pub fn channel_access_snapshot(
    store: &Store, id: &str,
) -> Result<(ImChannelConfig, Vec<PairingCodeRecord>), nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        require_channel(view, id)?;
        Ok((read_channel_config(view, id)?, read_pairings(view, id)?))
    })
}

/// HTTP validators cover the same snapshot presented to the editor. An approval or
/// an incoming pairing request can change it between GET and PUT.
pub fn channel_access_tag(id: &str, config: &ImChannelConfig, pending: &[PairingCodeRecord]) -> String {
    let bytes = serde_json::to_vec(&(id, config, pending)).expect("serializable channel access");
    format!("\"{}\"", nola_types::sha256_hex(&bytes))
}

pub fn edit_channel_access(
    store: &Store, id: &str, expected: Option<&str>, edit: impl FnOnce(&mut ImChannelConfig),
) -> Result<ImChannelConfig, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        let view = tx.snapshot();
        require_channel(&view, id)?;
        let mut config = read_channel_config(&view, id)?;
        if let Some(tags) = expected.filter(|s| s.trim() != "*") {
            let current = channel_access_tag(id, &config, &read_pairings(&view, id)?);
            if !tags.split(',').any(|tag| tag.trim() == current) {
                return Err(nola_store::StoreError::Conflict("access_changed".into()));
            }
        }
        edit(&mut config);
        tx.set_kv(&format!("{IM_CONFIG_KV_PREFIX}{id}"), &serde_json::to_value(&config)?)?;
        Ok(config)
    })
}

fn update_im_channel_config(
    store: &Store, id: &str, edit: impl FnOnce(&mut ImChannelConfig),
) -> Result<ImChannelConfig, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        let mut cfg = read_channel_config(&tx.snapshot(), id)?;
        edit(&mut cfg);
        tx.set_kv(&format!("{IM_CONFIG_KV_PREFIX}{id}"), &serde_json::to_value(&cfg)?)?;
        Ok(cfg)
    })
}

fn sender_allowed(cfg: &ImChannelConfig, sender: &str) -> bool {
    cfg.open_dm || (!sender.is_empty() && cfg.allowed_users.iter().any(|u| u.trim() == sender))
}

/// The common, already-authorized path needs no writer lock. Unknown senders are
/// checked again under the same transaction as code issuance and expiry.
pub(crate) fn try_evaluate_sender_access(
    store: &Store, id: &str, sender: &str,
) -> Result<ImAccessDecision, String> {
    let sender = sender.trim();
    let cfg = store.with_read_snapshot(|view| read_channel_config(view, id)).map_err(|e| e.to_string())?;
    if sender_allowed(&cfg, sender) { return Ok(ImAccessDecision::Allowed); }
    store.with_write_tx(|tx| sender_access(tx, id, sender)).map_err(|e| e.to_string())
}

fn sender_access(tx: &StoreTx<'_>, id: &str, sender: &str) -> Result<ImAccessDecision, StoreError> {
    let sender = sender.trim();
    let view = tx.snapshot();
    if sender_allowed(&read_channel_config(&view, id)?, sender) {
        return Ok(ImAccessDecision::Allowed);
    }
    if sender.is_empty() { return Err(StoreError::Other("missing_sender".into())); }
    let mut codes = read_pairings(&view, id)?;
    if let Some(record) = codes.iter().find(|r| r.sender_id == sender) {
        return Ok(ImAccessDecision::PairingRequired { code: record.code.clone() });
    }
    let now = now_ms();
    let random = SystemRandom::new();
    let code = (0..16).find_map(|_| {
        let mut bytes = [0u8; 4];
        random.fill(&mut bytes).ok()?;
        let code = format!("{:06}", u32::from_be_bytes(bytes) % 1_000_000);
        (!codes.iter().any(|r| r.code == code)).then_some(code)
    }).ok_or_else(|| StoreError::Other("pairing_unavailable".into()))?;
    if codes.len() >= MAX_PENDING_PAIRINGS { codes.remove(0); }
    codes.push(PairingCodeRecord {
        code: code.clone(), sender_id: sender.to_owned(), created_at_ms: now, expires_at_ms: now + PAIRING_TTL_MS,
    });
    tx.set_kv(&format!("{IM_PAIRING_KV_PREFIX}{id}"), &serde_json::to_value(codes)?)?;
    Ok(ImAccessDecision::PairingRequired { code })
}

pub fn list_pending_pairings(store: &Store, channel_id: &str) -> Vec<PairingCodeRecord> {
    store.with_read_snapshot(|view| read_pairings(view, channel_id)).unwrap_or_default()
}

#[derive(Clone, Copy)]
pub enum ChannelApproval<'a> {
    Code(&'a str),
    Sender(&'a str),
}

pub fn approve_channel_access(store: &Store, id: &str, target: ChannelApproval<'_>) -> Result<String, nola_store::StoreError> {
    use nola_store::StoreError;
    store.with_write_tx(|tx| {
        let view = tx.snapshot();
        require_channel(&view, id)?;
        let mut codes = read_pairings(&view, id)?;
        let sender = match target {
            ChannelApproval::Sender(sender) => sender.trim(),
            ChannelApproval::Code(code) => {
                let mut matches = codes.iter().filter(|r| r.code == code.trim());
                let first = matches.next().filter(|_| matches.next().is_none())
                    .ok_or_else(|| StoreError::Conflict("inactive_pairing".into()))?;
                first.sender_id.trim()
            }
        }.to_owned();
        if sender.is_empty() { return Err(StoreError::Other("missing_sender".into())); }
        let mut cfg = read_channel_config(&view, id)?;
        if !cfg.allowed_users.iter().any(|u| u.trim() == sender) {
            cfg.allowed_users.push(sender.clone());
            tx.set_kv(&format!("{IM_CONFIG_KV_PREFIX}{id}"), &serde_json::to_value(cfg)?)?;
        }
        let previous = codes.len();
        codes.retain(|r| r.sender_id.trim() != sender);
        if previous != codes.len() {
            tx.set_kv(&format!("{IM_PAIRING_KV_PREFIX}{id}"), &serde_json::to_value(codes)?)?;
        }
        Ok(sender)
    })
}

/// Positional CLI input retains support for direct sender IDs. Six-digit values
/// are codes, with an explicit sender: prefix for numeric IDs of the same length.
pub fn approve_pairing_or_sender(store: &Store, channel_id: &str, code_or_sender: &str) -> Result<String, String> {
    let raw = code_or_sender.trim();
    let is_code = |s: &str| s.len() == 6 && s.bytes().all(|ch| ch.is_ascii_digit());
    let target = if is_code(raw) {
        ChannelApproval::Code(raw)
    } else {
        ChannelApproval::Sender(raw.strip_prefix("sender:").filter(|s| is_code(s)).unwrap_or(raw))
    };
    approve_channel_access(store, channel_id, target).map_err(|e| e.to_string())
}

pub fn pairing_notice_text_for_channel(channel_kind: &str, channel_id: &str, sender_id: &str, code: &str) -> String {
    pairing_notice_text_for_locale(resolve_im_locale(None, channel_kind), channel_id, sender_id, code)
}

pub fn pairing_notice_text_for_locale(locale: &str, channel_id: &str, sender_id: &str, code: &str) -> String {
    im_fmt(locale, ["Access pending approval.\nPairing code: {code}\nSender ID: {sender_id}\n\nApprove on your Nola host:\n  nola channel approve {channel_id} {code}", "访问等待审批。\n配对码：{code}\n发送者 ID：{sender_id}\n\n请在 Nola 主机上批准：\n  nola channel approve {channel_id} {code}", "存取等待核准。\n配對碼：{code}\n傳送者 ID：{sender_id}\n\n請在 Nola 主機上核准：\n  nola channel approve {channel_id} {code}", "アクセスは承認待ちです。\nペアリングコード：{code}\n送信者 ID：{sender_id}\n\nNola ホストで承認してください：\n  nola channel approve {channel_id} {code}", "접근 승인 대기 중입니다.\n페어링 코드: {code}\n발신자 ID: {sender_id}\n\nNola 호스트에서 승인하세요:\n  nola channel approve {channel_id} {code}", "Zugriff wartet auf Freigabe.\nKopplungscode: {code}\nAbsender-ID: {sender_id}\n\nAuf dem Nola-Host freigeben:\n  nola channel approve {channel_id} {code}", "Acceso pendiente de aprobación.\nCódigo de vinculación: {code}\nID del remitente: {sender_id}\n\nAprobar en tu host de Nola:\n  nola channel approve {channel_id} {code}", "Accès en attente d'approbation.\nCode d'appairage : {code}\nID expéditeur : {sender_id}\n\nApprouver sur votre hôte Nola :\n  nola channel approve {channel_id} {code}", "Доступ ожидает подтверждения.\nКод сопряжения: {code}\nID отправителя: {sender_id}\n\nПодтвердите на хосте Nola:\n  nola channel approve {channel_id} {code}", "Acesso aguardando aprovação.\nCódigo de pareamento: {code}\nID do remetente: {sender_id}\n\nAprove no seu host Nola:\n  nola channel approve {channel_id} {code}", "الوصول بانتظار الموافقة.\nرمز الإقران: {code}\nمعرّف المرسل: {sender_id}\n\nوافق على مضيف Nola الخاص بك:\n  nola channel approve {channel_id} {code}", "Accesso in attesa di approvazione.\nCodice di abbinamento: {code}\nID mittente: {sender_id}\n\nApprova sul tuo host Nola:\n  nola channel approve {channel_id} {code}", "एक्सेस स्वीकृति के लिए लंबित है।\nपेयरिंग कोड: {code}\nप्रेषक ID: {sender_id}\n\nअपने Nola Host पर स्वीकृत करें:\n  nola channel approve {channel_id} {code}", "Akses menunggu persetujuan.\nKode pemasangan: {code}\nID Pengirim: {sender_id}\n\nSetujui di host Nola Anda:\n  nola channel approve {channel_id} {code}"], &[("code", code), ("sender_id", sender_id), ("channel_id", channel_id)])
}

#[derive(Debug, Clone, Serialize)]
pub struct ImChannelConversationSummary {
    pub session_id: String,
    pub title: String,
    pub chat_id: String,
    pub sender: String,
    pub workspace_root: String,
    pub message_count: usize,
    pub last_message_preview: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImChannelAttachment {
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImOutboundImage {
    pub path: PathBuf,
    pub filename: String,
    pub mime_type: String,
    pub bytes_len: usize,
    pub sha256: String,
    pub uri: String,
}

impl ImOutboundImage {
    /// The upload must be the exact artifact selected during this turn. A
    /// later tool or another process can change the path while a reply streams.
    fn verified_bytes(&self) -> Result<Vec<u8>, String> {
        let video = self.mime_type.starts_with("video/");
        let limit = if video { MAX_OUTBOUND_VIDEO_BYTES } else { MAX_INBOUND_IMAGE_BYTES };
        if self.bytes_len == 0 || self.bytes_len > limit || std::fs::canonicalize(&self.path).ok().as_ref() != Some(&self.path) {
            return Err("invalid_outbound_media".into());
        }
        let (_, bytes) = nola_tools::file_pipeline::read_regular_file_bounded(&self.path, self.bytes_len as u64)
            .map_err(|_| "outbound_media_unavailable")?;
        let mime = if video { nola_types::media::video_mime(&bytes) } else { nola_types::media::image_mime(&bytes) };
        if bytes.len() != self.bytes_len || mime != Some(self.mime_type.as_str()) || hex::encode(Sha256::digest(&bytes)) != self.sha256 {
            return Err("outbound_media_changed".into());
        }
        Ok(bytes)
    }
}

pub type ImOutboundVideo = ImOutboundImage;

#[derive(Debug, Clone, Default)]
pub struct ImTurnOutput {
    pub text: String,
    pub outbound_images: Vec<ImOutboundImage>,
    pub outbound_videos: Vec<ImOutboundVideo>,
}

pub type ExtraToolsHook = Arc<dyn Fn(&Store, &mut nola_tools::ToolRegistry) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct ImChannelMessageItem {
    pub seq: i64,
    pub direction: String,
    pub sender: String,
    pub chat_id: String,
    pub text: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ImChannelAttachment>,
}

fn sanitize_thread_segment_compat(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if clean.is_empty() { "default".into() } else { clean }
}

fn channel_session_prefixes(channel_id: &str) -> Vec<String> {
    let p1 = format!("channel_{}_", sanitize_session_segment(channel_id));
    let p2 = format!("channel_{}_", sanitize_thread_segment_compat(channel_id));
    if p1 == p2 { vec![p1] } else { vec![p1, p2] }
}

fn binding_kv_prefix(channel_id: &str) -> String {
    format!("{IM_BINDING_KV_PREFIX}{}:", sanitize_session_segment(channel_id))
}

fn truncate_preview(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn read_recent_session_events(store: &Store, session_id: &str, max_events: usize) -> Vec<nola_store::StoredEvent> {
    let max_seq = store.latest_event_sequence(session_id).unwrap_or(0);
    if max_seq <= 0 {
        return Vec::new();
    }
    let from_seq = max_seq.saturating_sub(max_events as i64).max(1);
    store.read_event_range(session_id, from_seq, max_events.saturating_add(16)).unwrap_or_default()
}

fn parse_event_attachments(payload: &Value) -> Vec<ImChannelAttachment> {
    payload
        .get("attachments")
        .and_then(|v| serde_json::from_value::<Vec<ImChannelAttachment>>(v.clone()).ok())
        .unwrap_or_default()
}

fn extract_channel_messages_from_events(
    events: &[nola_store::StoredEvent],
    channel_id: &str,
) -> Vec<ImChannelMessageItem> {
    let build_item = |ev: &nola_store::StoredEvent, dir: &str, text_keys: &[&str], sender: String, with_att: bool| {
        let text = text_keys
            .iter()
            .find_map(|k| ev.payload.get(*k).and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let chat_id = ev.payload.get("chat_id").and_then(Value::as_str).unwrap_or("").trim().to_string();
        ImChannelMessageItem {
            seq: ev.seq,
            direction: dir.to_string(),
            sender,
            chat_id,
            text,
            created_at_ms: ev.created_at_ms,
            attachments: if with_att { parse_event_attachments(&ev.payload) } else { Vec::new() },
        }
    };

    let mut items: Vec<ImChannelMessageItem> = Vec::new();
    let mut last_chat_assistant_text: Option<String> = None;

    for ev in events {
        match ev.kind.as_str() {
            "messaging_inbound" => {
                if ev.payload.get("channel_id").and_then(Value::as_str).is_some_and(|c| c != channel_id) {
                    continue;
                }
                let sender = ev.payload.get("sender").and_then(Value::as_str).unwrap_or("").trim().to_string();
                last_chat_assistant_text = None;
                items.push(build_item(ev, "inbound", &["text", "content"], sender, true));
            }
            "messaging_outbound" => {
                if ev.payload.get("channel_id").and_then(Value::as_str).is_some_and(|c| c != channel_id) {
                    continue;
                }
                let item = build_item(ev, "outbound", &["text", "reply", "content"], "assistant".into(), true);
                let trimmed = item.text.trim();
                if !trimmed.is_empty() && last_chat_assistant_text.as_deref() == Some(trimmed) {
                    if let Some(prev) = items.last_mut().filter(|p| p.direction == "outbound") {
                        if prev.attachments.is_empty() && !item.attachments.is_empty() {
                            prev.attachments = item.attachments;
                        }
                        if prev.chat_id.is_empty() && !item.chat_id.is_empty() {
                            prev.chat_id = item.chat_id;
                        }
                        last_chat_assistant_text = None;
                        continue;
                    }
                }
                last_chat_assistant_text = None;
                items.push(item);
            }
            "user_message" | "chat_user" => {
                let sender = ev.payload.get("sender").and_then(Value::as_str).unwrap_or("user").trim().to_string();
                last_chat_assistant_text = None;
                items.push(build_item(ev, "inbound", &["text", "content"], sender, false));
            }
            "assistant_message" | "chat_assistant" => {
                let item = build_item(ev, "outbound", &["text", "content"], "assistant".into(), false);
                let trimmed = item.text.trim().to_string();
                last_chat_assistant_text = (!trimmed.is_empty()).then_some(trimmed);
                items.push(item);
            }
            "turn_completed" => {
                let text = ["final_text", "text", "content"]
                    .iter()
                    .find_map(|k| ev.payload.get(*k).and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(t) = text {
                    if last_chat_assistant_text.is_none() {
                        last_chat_assistant_text = Some(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    items
}

/// List conversations belonging to a messaging channel, sorted descending by `updated_at_ms`.
pub fn list_channel_conversations(
    store: &Store,
    channel_id: &str,
    limit: usize,
) -> Result<Vec<ImChannelConversationSummary>, String> {
    let channel_id = channel_id.trim();
    if channel_id.is_empty() {
        return Err("channel_id must not be empty".into());
    }
    let cap = limit.clamp(1, 200);
    let prefixes = channel_session_prefixes(channel_id);
    let mut session_ids = std::collections::BTreeSet::<String>::new();
    let mut binding_meta: HashMap<String, (String, Option<String>, i64)> = HashMap::new();

    for sess in store.list_sessions(500).map_err(|e| e.to_string())? {
        if prefixes.iter().any(|p| sess.id.starts_with(p)) {
            session_ids.insert(sess.id);
        }
    }

    let binding_prefix = binding_kv_prefix(channel_id);
    for (kv_key, kv_val) in store.list_kv_prefix(&binding_prefix).map_err(|e| e.to_string())? {
        if let Ok(binding) = serde_json::from_value::<ImThreadBinding>(kv_val) {
            let sid = binding.session_id.trim().to_string();
            if !sid.is_empty() {
                let thread_id = kv_key.strip_prefix(&binding_prefix).unwrap_or("").to_string();
                binding_meta.insert(sid.clone(), (thread_id, binding.workspace_root, binding.updated_at_ms));
                session_ids.insert(sid);
            }
        }
    }

    if let Ok(events) = store.search_events_fts(None, channel_id, 500) {
        for ev in events {
            if matches!(ev.kind.as_str(), "messaging_inbound" | "messaging_outbound")
                && ev.payload.get("channel_id").and_then(Value::as_str) == Some(channel_id)
                && !ev.scope.trim().is_empty()
            {
                session_ids.insert(ev.scope);
            }
        }
    }

    let mut summaries = Vec::with_capacity(session_ids.len());
    for session_id in session_ids {
        let sess_opt = store.get_session(&session_id).ok().flatten();
        let events = read_recent_session_events(store, &session_id, 2000);
        let messages = extract_channel_messages_from_events(&events, channel_id);
        let bind = binding_meta.get(&session_id);

        let chat_id = messages
            .iter()
            .rev()
            .find_map(|m| (!m.chat_id.is_empty()).then(|| m.chat_id.clone()))
            .or_else(|| bind.and_then(|(tid, _, _)| (!tid.is_empty()).then(|| tid.clone())))
            .or_else(|| prefixes.iter().find_map(|p| session_id.strip_prefix(p).map(ToString::to_string)))
            .unwrap_or_default();
        let sender = messages
            .iter()
            .rev()
            .find_map(|m| (m.direction == "inbound" && !m.sender.is_empty()).then(|| m.sender.clone()))
            .unwrap_or_default();
        let last_message_preview = messages
            .last()
            .map(|m| nola_types::strip_markdown_preview(&m.text, 160))
            .unwrap_or_default();
        let title = sess_opt
            .as_ref()
            .map(|s| s.title.trim())
            .filter(|t| !t.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                messages
                    .iter()
                    .find(|m| m.direction == "inbound" && !m.text.trim().is_empty())
                    .map(|m| truncate_preview(&m.text, 64))
            })
            .or_else(|| (!chat_id.is_empty()).then(|| chat_id.clone()))
            .unwrap_or_else(|| session_id.clone());
        let workspace_root = sess_opt
            .as_ref()
            .map(|s| s.workspace_root.trim())
            .filter(|w| !w.is_empty())
            .map(ToString::to_string)
            .or_else(|| bind.and_then(|(_, ws, _)| ws.clone()))
            .unwrap_or_default();

        let first_msg_ts = messages.first().map_or(0, |m| m.created_at_ms);
        let last_msg_ts = messages.last().map_or(0, |m| m.created_at_ms);
        let bind_ts = bind.map_or(0, |(_, _, ts)| *ts);
        let sess_created = sess_opt.as_ref().map_or(0, |s| s.created_at_ms);
        let sess_updated = sess_opt.as_ref().map_or(0, |s| s.updated_at_ms);
        let created_at_ms = if sess_created > 0 { sess_created } else if first_msg_ts > 0 { first_msg_ts } else { bind_ts };
        let updated_at_ms = sess_updated.max(last_msg_ts).max(bind_ts).max(created_at_ms);

        summaries.push(ImChannelConversationSummary {
            session_id,
            title,
            chat_id,
            sender,
            workspace_root,
            message_count: messages.len(),
            last_message_preview,
            created_at_ms,
            updated_at_ms,
        });
    }

    summaries.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then_with(|| a.session_id.cmp(&b.session_id)));
    summaries.truncate(cap);
    Ok(summaries)
}

/// List chronological messages for a specific conversation owned by `channel_id`.
pub fn list_channel_conversation_messages(
    store: &Store,
    channel_id: &str,
    session_id: &str,
    limit: usize,
) -> Result<Vec<ImChannelMessageItem>, String> {
    let (channel_id, session_id) = (channel_id.trim(), session_id.trim());
    if channel_id.is_empty() || session_id.is_empty() {
        return Err("channel_id and session_id must not be empty".into());
    }
    let cap = limit.clamp(1, 500);
    let prefixes = channel_session_prefixes(channel_id);
    let events = read_recent_session_events(store, session_id, 2000);

    let owned = prefixes.iter().any(|p| session_id.starts_with(p))
        || store
            .list_kv_prefix(&binding_kv_prefix(channel_id))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_value::<ImThreadBinding>(v).ok())
            .any(|b| b.session_id.trim() == session_id)
        || events.iter().any(|ev| {
            matches!(ev.kind.as_str(), "messaging_inbound" | "messaging_outbound")
                && ev.payload.get("channel_id").and_then(Value::as_str) == Some(channel_id)
        });
    if !owned {
        return Err(format!("session '{session_id}' does not belong to channel '{channel_id}'"));
    }

    let mut items = extract_channel_messages_from_events(&events, channel_id);
    if items.len() > cap {
        items.drain(..items.len() - cap);
    }
    Ok(items)
}

fn sanitize_session_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();
    if cleaned.is_empty() { "default".into() } else { cleaned }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImThreadBinding {
    pub session_id: String,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

pub const SUPPORTED_IM_LOCALES: [&str; 14] = [
    "zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru",
    "pt-BR", "ar", "it", "hi", "id",
];

fn im_t<T: Copy>(locale: &str, table: [T; 14]) -> T {
    table[text_column(locale)]
}

fn im_fmt(locale: &str, templates: [&str; 14], args: &[(&str, &str)]) -> String {
    let tpl = im_t(locale, templates);
    let mut out = String::with_capacity(tpl.len() + 32);
    let mut rest = tpl;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        if let Some(close) = rest.find('}') {
            let key = &rest[..close];
            if let Some((_, val)) = args.iter().find(|(k, _)| *k == key) {
                out.push_str(val);
            } else {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
            rest = &rest[close + 1..];
        } else {
            out.push('{');
            break;
        }
    }
    out.push_str(rest);
    out
}

pub fn normalize_im_locale(raw: &str) -> Option<&'static str> {
    let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
    if norm.is_empty() {
        return None;
    }
    match norm.as_str() {
        "zh-hans" | "zh-cn" | "zh-sg" | "zh" | "cn" | "chinese" | "中文" | "简体" | "简体中文" => Some("zh-Hans"),
        "zh-hant" | "zh-tw" | "zh-hk" | "zh-mo" | "tw" | "hk" | "繁体" | "繁體" | "繁体中文" | "繁體中文" => Some("zh-Hant"),
        "en" | "en-us" | "en-gb" | "english" | "英文" | "英语" => Some("en"),
        "ja" | "jp" | "ja-jp" | "japanese" | "日本語" | "日语" | "日文" => Some("ja"),
        "ko" | "kr" | "ko-kr" | "korean" | "한국어" | "韩语" | "韩文" => Some("ko"),
        "de" | "de-de" | "german" | "deutsch" | "德语" => Some("de"),
        "es" | "es-es" | "spanish" | "español" | "espanol" | "西班牙语" => Some("es"),
        "fr" | "fr-fr" | "french" | "français" | "francais" | "法语" => Some("fr"),
        "ru" | "ru-ru" | "russian" | "русский" | "俄语" => Some("ru"),
        "pt" | "pt-br" | "pt-pt" | "portuguese" | "português" | "portugues" | "葡萄牙语" => Some("pt-BR"),
        "ar" | "ar-sa" | "ar-eg" | "ar-ae" | "arabic" | "العربية" | "阿拉伯语" => Some("ar"),
        "it" | "it-it" | "italian" | "italiano" | "意大利语" => Some("it"),
        "hi" | "hi-in" | "hindi" | "हिन्दी" | "印地语" => Some("hi"),
        "id" | "id-id" | "in" | "in-id" | "indonesian" | "bahasa indonesia" | "印尼语" => Some("id"),
        _ => [
            ("zh-tw", "zh-Hant"), ("zh-hk", "zh-Hant"), ("zh-mo", "zh-Hant"), ("zh-hant", "zh-Hant"),
            ("zh", "zh-Hans"), ("en", "en"), ("ja", "ja"), ("ko", "ko"),
            ("de", "de"), ("es", "es"), ("fr", "fr"), ("ru", "ru"),
            ("pt", "pt-BR"), ("ar", "ar"), ("it", "it"), ("hi", "hi"), ("id", "id"), ("in", "id"),
        ]
        .iter()
        .find_map(|&(pfx, loc)| norm.starts_with(pfx).then_some(loc)),
    }
}

pub fn im_locale_display_name(locale: &str) -> &'static str {
    nola_types::locale::LOCALE_NAMES[text_column(locale)]
}

pub fn resolve_im_locale(binding: Option<&ImThreadBinding>, channel_kind: &str) -> &'static str {
    if let Some(loc) = binding.and_then(|b| b.locale.as_deref()).and_then(normalize_im_locale) {
        return loc;
    }
    if matches!(
        channel_kind.trim().to_ascii_lowercase().as_str(),
        "weixin" | "wechat" | "wechat_official" | "wecom" | "we_com" | "dingtalk" | "feishu"
    ) {
        return "zh-Hans";
    }
    for env_key in ["LC_ALL", "LANG"] {
        if let Some(val) = non_empty_env(env_key) {
            if val.eq_ignore_ascii_case("C") || val.eq_ignore_ascii_case("POSIX") {
                continue;
            }
            if let Some(loc) = normalize_im_locale(val.split('.').next().unwrap_or(&val)) {
                return loc;
            }
        }
    }
    "en"
}

fn is_reset_keyword(arg: &str) -> bool {
    matches!(
        arg.trim().to_ascii_lowercase().as_str(),
        "default" | "reset" | "auto" | "clear" | "默认" | "預設" | "重置"
    )
}

#[derive(Debug, Clone)]
pub struct ImAvailableModel {
    pub id: String,
    pub display_name: String,
    pub provider: String,
    pub model_id: String,
    pub base_url: String,
    pub protocol: nola_types::ModelProtocol,
    pub connection_id: String,
    pub context_window: Option<usize>,
    pub compact_threshold_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
}

fn parse_im_model_protocol(raw: &str) -> nola_types::ModelProtocol {
    match raw.trim().to_ascii_lowercase().as_str() {
        "responses" | "openai_responses" | "open_ai_responses" => ModelProtocol::OpenAiResponses,
        "anthropic" | "anthropic_messages" => ModelProtocol::AnthropicMessages,
        "siwc_responses" | "siwc" | "chatgpt" => ModelProtocol::SiwcResponses,
        "gemini" | "google_gemini" | "google" => ModelProtocol::Gemini,
        "antigravity_acp" | "antigravity" | "agy_acp" | "agy" => ModelProtocol::AntigravityAcp,
        _ => ModelProtocol::OpenAiChat,
    }
}

fn applied_config_connections(store: &Store) -> Vec<Value> {
    store
        .get_kv(crate::tool_policy::KV_APPLIED_CONFIG)
        .ok()
        .flatten()
        .and_then(|v| v.pointer("/llm/connections").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn load_im_disabled_connections_and_models(
    store: &Store,
) -> (std::collections::HashSet<String>, std::collections::HashSet<(String, String)>) {
    let mut disabled_conns = std::collections::HashSet::new();
    let mut disabled_models = std::collections::HashSet::new();
    for rec in store.list_module_records::<Value>("model_connection").unwrap_or_default() {
        if rec.get("enabled").and_then(Value::as_bool) == Some(false) {
            if let Some(id) = first_str(&rec, &["id"]) {
                disabled_conns.insert(id.to_string());
            }
        }
    }
    if let Ok(Some(Value::Array(arr))) = store.get_kv("model_disabled_connections") {
        for item in arr {
            if let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                disabled_conns.insert(id.to_string());
            }
        }
    }
    if let Ok(Some(Value::Array(arr))) = store.get_kv("model_disabled_models") {
        for item in arr {
            if let Some((cid, mid)) = item.as_str().and_then(|s| s.trim().split_once(':')) {
                let (c, m) = (cid.trim(), mid.trim());
                if !c.is_empty() && !m.is_empty() {
                    disabled_models.insert((c.to_string(), m.to_string()));
                }
            } else if let (Some(c), Some(m)) = (
                first_str(&item, &["connection_id", "connection"]),
                first_str(&item, &["model_id", "model"]),
            ) {
                disabled_models.insert((c.to_string(), m.to_string()));
            }
        }
    }
    if let Ok(Some(Value::Array(profiles))) = store.get_kv("web_model_profiles") {
        for prof in profiles {
            let ep_id = first_str(&prof, &["/endpoint/id"]);
            if prof.pointer("/endpoint/enabled").and_then(Value::as_bool) == Some(false) {
                if let Some(id) = ep_id {
                    disabled_conns.insert(id.to_string());
                }
            }
            if prof.get("enabled").and_then(Value::as_bool) == Some(false) {
                if let (Some(c), Some(m)) = (ep_id, first_str(&prof, &["modelName", "model_name", "modelId"])) {
                    disabled_models.insert((c.to_string(), m.to_string()));
                }
            }
        }
    }
    (disabled_conns, disabled_models)
}

struct ParsedModelParams {
    context_window: Option<usize>,
    compact_threshold_tokens: Option<usize>,
    max_output_tokens: Option<usize>,
    temperature: Option<f64>,
    top_p: Option<f64>,
    top_k: Option<u32>,
}

fn parse_model_params(v: Option<&Value>) -> ParsedModelParams {
    let u = |keys: &[&str]| v.and_then(|o| keys.iter().find_map(|k| o.get(*k)).and_then(Value::as_u64));
    let f = |keys: &[&str]| v.and_then(|o| keys.iter().find_map(|k| o.get(*k)).and_then(Value::as_f64));
    ParsedModelParams {
        context_window: u(&["maxContextLength", "context_window"]).map(|n| n as usize),
        compact_threshold_tokens: u(&["compactThresholdTokens", "compact_threshold_tokens"]).map(|n| n as usize),
        max_output_tokens: u(&["maxOutputTokens", "max_output_tokens"]).map(|n| n as usize),
        temperature: f(&["temperature"]),
        top_p: f(&["topP", "top_p"]),
        top_k: u(&["topK", "top_k"]).and_then(|n| u32::try_from(n).ok()),
    }
}

pub fn list_im_available_models(store: &Store, default_route: &ModelRouteConfig) -> Vec<ImAvailableModel> {
    let (disabled_conns, disabled_models) = load_im_disabled_connections_and_models(store);
    let conns = applied_config_connections(store);
    let conn_map: HashMap<&str, &Value> = conns
        .iter()
        .filter_map(|c| first_str(c, &["id"]).map(|id| (id, c)))
        .collect();

    let mut out = Vec::new();
    let mut seen_pairs = std::collections::HashSet::new();

    if let Ok(Some(Value::Array(profiles))) = store.get_kv("web_model_profiles") {
        for prof in profiles {
            if prof.get("enabled").and_then(Value::as_bool) == Some(false)
                || prof.pointer("/endpoint/enabled").and_then(Value::as_bool) == Some(false)
            {
                continue;
            }
            if let Some(caps) = prof.get("capabilities").and_then(Value::as_array) {
                if !caps.is_empty() && !caps.iter().any(|c| c.as_str() == Some("chat")) {
                    continue;
                }
            }
            let Some(model_id) = first_str(&prof, &["modelName", "model_name", "modelId"]) else {
                continue;
            };
            let connection_id = first_str(&prof, &["/endpoint/id", "connectionId"])
                .unwrap_or(&default_route.connection_id)
                .to_string();
            if disabled_conns.contains(&connection_id)
                || disabled_models.contains(&(connection_id.clone(), model_id.to_string()))
            {
                continue;
            }
            let conn_val = conn_map.get(connection_id.as_str()).copied();
            let base_url = first_str(&prof, &["/endpoint/baseURL", "/endpoint/url"])
                .or_else(|| conn_val.and_then(|c| first_str(c, &["endpoint"])))
                .unwrap_or("")
                .to_string();
            if connection_id != default_route.connection_id && base_url.is_empty() {
                continue;
            }
            if !seen_pairs.insert((connection_id.clone(), model_id.to_string())) {
                continue;
            }
            let id = first_str(&prof, &["id", "profile_id"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{connection_id}:{model_id}"));
            let display_name = first_str(&prof, &["displayName", "display_name"]).unwrap_or(model_id).to_string();
            let provider = first_str(&prof, &["/endpoint/name", "provider"])
                .or_else(|| conn_val.and_then(|c| first_str(c, &["provider"])))
                .unwrap_or(&connection_id)
                .to_string();
            let proto_str = first_str(&prof, &["protocol", "/endpoint/wireProtocol", "/endpoint/protocol"])
                .or_else(|| conn_val.and_then(|c| first_str(c, &["protocol"])))
                .unwrap_or("chat_completions");
            let p = parse_model_params(prof.get("parameters"));
            out.push(ImAvailableModel {
                id,
                display_name,
                provider,
                model_id: model_id.to_string(),
                base_url,
                protocol: parse_im_model_protocol(proto_str),
                connection_id,
                context_window: p.context_window,
                compact_threshold_tokens: p.compact_threshold_tokens,
                max_output_tokens: p.max_output_tokens,
                temperature: p.temperature,
                top_p: p.top_p,
                top_k: p.top_k,
            });
        }
    }

    for conn in &conns {
        let Some(conn_id) = first_str(conn, &["id"]) else { continue; };
        if disabled_conns.contains(conn_id) {
            continue;
        }
        let base_url = first_str(conn, &["endpoint"]).unwrap_or("").to_string();
        if conn_id != default_route.connection_id && base_url.is_empty() {
            continue;
        }
        let provider = first_str(conn, &["provider"]).unwrap_or(conn_id).to_string();
        let protocol = parse_im_model_protocol(first_str(conn, &["protocol"]).unwrap_or("chat_completions"));
        if let Some(models) = conn.get("models").and_then(Value::as_array) {
            for m in models {
                let Some(mid) = first_str(m, &["id"]) else { continue; };
                let pair = (conn_id.to_string(), mid.to_string());
                if disabled_models.contains(&pair) || !seen_pairs.insert(pair) {
                    continue;
                }
                let display_name = first_str(m, &["display_name", "displayName"]).unwrap_or(mid).to_string();
                let p = parse_model_params(Some(m));
                out.push(ImAvailableModel {
                    id: format!("{conn_id}:{mid}"),
                    display_name,
                    provider: provider.clone(),
                    model_id: mid.to_string(),
                    base_url: base_url.clone(),
                    protocol,
                    connection_id: conn_id.to_string(),
                    context_window: p.context_window,
                    compact_threshold_tokens: p.compact_threshold_tokens,
                    max_output_tokens: p.max_output_tokens,
                    temperature: p.temperature,
                    top_p: p.top_p,
                    top_k: p.top_k,
                });
            }
        }
    }

    if out.is_empty() && !default_route.model.trim().is_empty() {
        out.push(ImAvailableModel {
            id: format!("{}:{}", default_route.connection_id, default_route.model),
            display_name: default_route.model.clone(),
            provider: default_route.connection_id.clone(),
            model_id: default_route.model.clone(),
            base_url: default_route.endpoint.clone(),
            protocol: default_route.protocol,
            connection_id: default_route.connection_id.clone(),
            context_window: Some(default_route.context_window),
            compact_threshold_tokens: default_route.compact_threshold_tokens,
            max_output_tokens: default_route.max_output_tokens,
            temperature: default_route.temperature,
            top_p: default_route.top_p,
            top_k: default_route.top_k,
        });
    }
    out
}

enum ImModelMatch {
    Found(ImAvailableModel),
    Ambiguous(usize),
    NotFound,
}

fn match_im_model_selector(models: &[ImAvailableModel], selector: &str) -> ImModelMatch {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return ImModelMatch::NotFound;
    }
    if let Ok(idx) = trimmed.parse::<usize>() {
        if (1..=models.len()).contains(&idx) {
            return ImModelMatch::Found(models[idx - 1].clone());
        }
    }
    if let Some(m) = models
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(trimmed) || format!("{}:{}", m.connection_id, m.model_id).eq_ignore_ascii_case(trimmed))
    {
        return ImModelMatch::Found(m.clone());
    }
    let pick = |pred: &dyn Fn(&ImAvailableModel) -> bool| -> Option<ImModelMatch> {
        let hits: Vec<_> = models.iter().filter(|m| pred(m)).collect();
        match hits.len() {
            0 => None,
            1 => Some(ImModelMatch::Found(hits[0].clone())),
            n => Some(ImModelMatch::Ambiguous(n)),
        }
    };
    let lower = trimmed.to_ascii_lowercase();
    pick(&|m| m.model_id.eq_ignore_ascii_case(trimmed))
        .or_else(|| pick(&|m| m.display_name.eq_ignore_ascii_case(trimmed)))
        .or_else(|| {
            pick(&|m| {
                m.id.to_ascii_lowercase().starts_with(&lower)
                    || m.model_id.to_ascii_lowercase().starts_with(&lower)
                    || m.display_name.to_ascii_lowercase().starts_with(&lower)
            })
        })
        .or_else(|| {
            pick(&|m| {
                m.id.to_ascii_lowercase().contains(&lower)
                    || m.model_id.to_ascii_lowercase().contains(&lower)
                    || m.display_name.to_ascii_lowercase().contains(&lower)
            })
        })
        .unwrap_or(ImModelMatch::NotFound)
}

fn open_vault_fallback(store: &Store) -> Option<Arc<Vault>> {
    let candidates = [
        store
            .get_kv("nola_vault_path")
            .ok()
            .flatten()
            .and_then(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from)),
        non_empty_env("NOLA_VAULT_PATH").map(PathBuf::from),
        user_home_dir().map(|h| h.join(".nola").join("vault.json")).filter(|p| p.is_file()),
    ];
    candidates.into_iter().flatten().find_map(|p| Vault::open_shared(&p).ok())
}

fn lookup_vault_secret_ref(vault: &Vault, cred_ref: &str) -> Option<String> {
    let trimmed = cred_ref.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(env_name) = trimmed.strip_prefix("env:") {
        return non_empty_env(env_name.trim());
    }
    [trimmed.to_string(), format!("credential:{trimmed}")]
        .iter()
        .find_map(|k| vault.get_secret(k).ok().flatten().filter(|s| !s.trim().is_empty()))
}

fn resolve_connection_key_for_im(
    store: &Store,
    vault: Option<&Vault>,
    conn_val: Option<&Value>,
    conn_id: &str,
    endpoint: &str,
    protocol: ModelProtocol,
) -> Option<String> {
    let fallback_vault = vault.is_none().then(|| open_vault_fallback(store)).flatten();
    let effective_vault = vault.or(fallback_vault.as_deref());

    if let Some(c) = conn_val {
        if let Some(cred_ref) = first_str(c, &["credential_ref", "credentialRef"]) {
            if let Some(env_name) = cred_ref.strip_prefix("env:") {
                if let Some(v) = non_empty_env(env_name.trim()) {
                    return Some(v);
                }
            } else if let Some(sec) = effective_vault.and_then(|v| lookup_vault_secret_ref(v, cred_ref)) {
                return Some(sec);
            }
        }
        if let Some(v) = first_str(c, &["api_key_env"]).and_then(non_empty_env) {
            return Some(v);
        }
        if let Some(raw_key) = first_str(c, &["api_key"]) {
            if let Some(env_name) = raw_key.strip_prefix("env:") {
                if let Some(v) = non_empty_env(env_name.trim()) {
                    return Some(v);
                }
            } else {
                return Some(raw_key.to_string());
            }
        }
    }
    if let Some(sec) = effective_vault
        .and_then(|v| v.get_secret(&format!("model_conn_key:{conn_id}")).ok().flatten())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(sec);
    }
    let parsed_url = Url::parse(endpoint).ok();
    let https_host = parsed_url
        .as_ref()
        .filter(|u| u.scheme() == "https" && u.port_or_known_default() == Some(443))
        .and_then(Url::host_str);
    if https_host == Some("api.openai.com") {
        if let Some(v) = non_empty_env("OPENAI_API_KEY") {
            return Some(v);
        }
    }
    if protocol == ModelProtocol::AnthropicMessages || https_host == Some("api.anthropic.com") {
        if let Some(v) = non_empty_env("ANTHROPIC_API_KEY") {
            return Some(v);
        }
    }
    if protocol == ModelProtocol::Gemini || https_host == Some("generativelanguage.googleapis.com") {
        if let Some(v) = non_empty_env("GEMINI_API_KEY") {
            return Some(v);
        }
    }
    None
}

/// Resolve the effective `ModelRouteConfig` for an IM turn, applying `model_override`
/// from `ImThreadBinding` when present and resolvable.
/// Returns `(effective_route, matched_model_opt, is_override_active)`.
pub fn resolve_im_effective_model_route(
    store: &Store,
    vault: Option<&Vault>,
    default_route: &ModelRouteConfig,
    model_override: Option<&str>,
) -> (ModelRouteConfig, Option<ImAvailableModel>, bool) {
    let models = list_im_available_models(store, default_route);
    let default_match = || {
        models
            .iter()
            .find(|m| m.connection_id == default_route.connection_id && m.model_id == default_route.model)
            .cloned()
    };
    let Some(sel) = model_override.map(str::trim).filter(|s| !s.is_empty()) else {
        return (default_route.clone(), default_match(), false);
    };
    let ImModelMatch::Found(matched) = match_im_model_selector(&models, sel) else {
        return (default_route.clone(), default_match(), false);
    };
    if matched.connection_id == default_route.connection_id && matched.model_id == default_route.model {
        return (default_route.clone(), Some(matched), true);
    }
    if matched.connection_id != default_route.connection_id && matched.base_url.trim().is_empty() {
        return (default_route.clone(), default_match(), false);
    }

    let mut effective = default_route.clone();
    effective.connection_id = matched.connection_id.clone();
    effective.model = matched.model_id.clone();
    if !matched.base_url.trim().is_empty() {
        effective.endpoint = matched.base_url.clone();
    }
    effective.protocol = matched.protocol;
    if let Some(cw) = matched.context_window {
        effective.context_window = cw;
    }
    effective.compact_threshold_tokens = matched.compact_threshold_tokens;
    effective.max_output_tokens = matched.max_output_tokens;
    effective.temperature = matched.temperature;
    effective.top_p = matched.top_p;
    effective.top_k = matched.top_k;
    effective.reasoning_effort = None;

    let conns = applied_config_connections(store);
    let conn_val = conns.iter().find(|c| c.get("id").and_then(Value::as_str) == Some(matched.connection_id.as_str()));
    let same_conn = matched.connection_id == default_route.connection_id;
    if !same_conn {
        effective.headers.clear();
    }
    if let Some(hdrs) = conn_val.and_then(|c| c.get("headers")).and_then(Value::as_object) {
        effective.headers.clear();
        for (k, v) in hdrs {
            if let Some(vs) = v.as_str() {
                effective.headers.insert(k.clone(), vs.to_string());
            }
        }
    }
    if !same_conn || effective.api_key.trim().is_empty() {
        let resolved = resolve_connection_key_for_im(
            store, vault, conn_val, &matched.connection_id, &effective.endpoint, effective.protocol,
        );
        if !same_conn {
            effective.api_key = resolved.unwrap_or_default();
        } else if let Some(k) = resolved {
            effective.api_key = k;
        }
    }
    (effective, Some(matched), true)
}

fn binding_kv_key(channel_id: &str, thread_id: &str) -> String {
    format!("{}{}", binding_kv_prefix(channel_id), sanitize_session_segment(thread_id))
}

fn default_channel_session_id(channel_id: &str, thread_id: &str) -> String {
    format!("channel_{}_{}", sanitize_session_segment(channel_id), sanitize_session_segment(thread_id))
}

pub fn load_im_thread_binding(store: &Store, channel_id: &str, thread_id: &str) -> Option<ImThreadBinding> {
    load_kv_json(store, &binding_kv_key(channel_id, thread_id))
}

/// Resolve all per-thread overrides once. Locale and model changes must not pin
/// a previously unbound channel to yesterday's default project.
pub(crate) struct ImThreadContext {
    pub session_id: String,
    pub workspace: PathBuf,
    binding: Option<ImThreadBinding>,
}

pub(crate) fn im_thread_context(
    store: &Store, channel: &str, thread: &str, default_workspace: &Path,
) -> Result<ImThreadContext, String> {
    store.with_read_snapshot(|view| {
        let binding = view.get_kv(&binding_kv_key(channel, thread))?
            .map(serde_json::from_value::<ImThreadBinding>).transpose()?;
        let session_id = binding.as_ref().map(|b| &b.session_id).filter(|v| !v.trim().is_empty())
            .cloned().unwrap_or_else(|| default_channel_session_id(channel, thread));
        let session = view.get_session(&session_id)?;
        let bound = session.as_ref().map(|s| s.workspace_root.as_str()).filter(|s| !s.is_empty())
            .or_else(|| binding.as_ref()?.workspace_root.as_deref().filter(|s| !s.is_empty()));
        let workspace = match bound {
            Some(path) => PathBuf::from(path),
            None => {
                let setting = view.get_kv(crate::automations_messaging::WORKER_KV_KEY)?;
                match setting.as_ref().and_then(|s| s.get("project_root")) {
                    None | Some(Value::Null) => default_workspace.to_owned(),
                    Some(Value::String(path)) if path.is_empty() => default_workspace.to_owned(),
                    Some(Value::String(path)) => PathBuf::from(path),
                    _ => return Err(nola_store::StoreError::Other("invalid_worker_settings".into())),
                }
            }
        };
        Ok(ImThreadContext { session_id, workspace, binding })
    }).map_err(|e| e.to_string())
}

pub fn resolve_im_thread_binding(
    store: &Store, channel_id: &str, thread_id: &str, default_workspace: &Path,
) -> (String, PathBuf) {
    im_thread_context(store, channel_id, thread_id, default_workspace)
        .map(|ctx| (ctx.session_id, ctx.workspace))
        .unwrap_or_default()
}

fn save_im_thread_binding(
    store: &Store, channel_id: &str, thread_id: &str, binding: &ImThreadBinding, switch_workspace: bool,
) -> Result<(), String> {
    let key = binding_kv_key(channel_id, thread_id);
    store.with_write_tx(|tx| {
        if switch_workspace {
            if let Some(mut session) = tx.get_session(&binding.session_id)? {
                if let Some(workspace) = &binding.workspace_root {
                    session.workspace_root.clone_from(workspace);
                    session.updated_at_ms = now_ms();
                    tx.upsert_session(&session)?;
                }
            }
        }
        tx.set_kv(&key, &serde_json::to_value(binding)?)
    }).map_err(|e| e.to_string())
}

fn im_directory_missing(locale: &str, path: &Path) -> String {
    im_fmt(locale, ["Directory does not exist: {0}", "目录不存在：{0}", "目錄不存在：{0}", "ディレクトリが存在しません：{0}", "디렉터리가 존재하지 않습니다: {0}", "Verzeichnis existiert nicht: {0}", "El directorio no existe: {0}", "Le répertoire n'existe pas : {0}", "Папка не существует: {0}", "O diretório não existe: {0}", "الدليل غير موجود: {0}", "La directory non esiste: {0}", "डायरेक्टरी मौजूद नहीं है: {0}", "Direktori tidak ada: {0}"], &[("0", &path.display().to_string())])
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = user_home_dir() {
            return home.join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = user_home_dir() {
            return home;
        }
    }
    PathBuf::from(trimmed)
}

/// The column of a channel's language in the shared command texts.
fn im_slash_command_menu(locale: &str) -> String {
    let column = text_column(locale);
    let mut lines = vec![im_t(locale, ["Nola commands:", "Nola 命令：", "Nola 指令：", "Nola のコマンド：", "Nola 명령어:", "Nola-Befehle:", "Comandos de Nola:", "Commandes de Nola :", "Команды Nola:", "Comandos do Nola:", "أوامر Nola:", "Comandi di Nola:", "Nola कमांड:", "Perintah Nola:"]).to_owned()];
    lines.extend(slash_commands(MESSAGES).map(|command| {
        let usage = format!("{} {}", command.name, command.arguments(MESSAGES)[column]);
        format!("{} — {}", usage.trim_end(), command.text[column])
    }));
    lines.join("\n")
}

fn im_unknown_command_text(locale: &str, cmd_display: &str) -> String {
    im_fmt(locale, ["Unknown command '{cmd_display}'. Send /help to list available commands.", "未知命令「{cmd_display}」。发送 /help 查看可用命令。", "未知指令「{cmd_display}」。傳送 /help 檢視可用指令。", "不明なコマンド「{cmd_display}」です。/help で利用可能なコマンドを確認してください。", "알 수 없는 명령어 '{cmd_display}'입니다. /help 로 사용 가능한 명령어를 확인하세요.", "Unbekannter Befehl '{cmd_display}'. Sende /help für verfügbare Befehle.", "Comando desconocido '{cmd_display}'. Envía /help para ver los comandos disponibles.", "Commande inconnue « {cmd_display} ». Envoyez /help pour la liste des commandes.", "Неизвестная команда «{cmd_display}». Отправьте /help для списка команд.", "Comando desconhecido '{cmd_display}'. Envie /help para listar os comandos disponíveis.", "أمر غير معروف '{cmd_display}'. أرسل /help لعرض الأوامر المتاحة.", "Comando sconosciuto '{cmd_display}'. Invia /help per elencare i comandi disponibili.", "अज्ञात कमांड '{cmd_display}'। उपलब्ध कमांड सूचीबद्ध करने के लिए /help भेजें।", "Perintah tidak dikenal '{cmd_display}'. Kirim /help untuk melihat daftar perintah yang tersedia."], &[("cmd_display", &format!("{}", cmd_display))])
}

fn im_untitled_label(locale: &str) -> &'static str {
    im_t(locale, ["(untitled)", "(无标题)", "(無標題)", "(無題)", "(제목 없음)", "(ohne Titel)", "(sin título)", "(sans titre)", "(без названия)", "(sem título)", "(بدون عنوان)", "(senza titolo)", "(शीर्षकहीन)", "(tanpa judul)"])
}

fn im_model_source_tag(locale: &str, is_override: bool) -> &'static str {
    let (ov, def) = im_t(locale, [
        ("session override", "default"), ("当前会话切换", "全局默认"), ("目前工作階段切換", "全域預設"), ("セッション切替", "既定"),
        ("세션 재정의", "전역 기본값"), ("Sitzungsauswahl", "Standard"), ("selección de sesión", "predeterminado"), ("choix de session", "par défaut"),
        ("выбрано для сессии", "по умолчанию"), ("substituição da sessão", "padrão"), ("تجاوز الجلسة", "افتراضي"),
        ("override sessione", "predefinito"), ("सत्र ओवरराइड", "डिफ़ॉल्ट"), ("penggantian sesi", "default"),
    ]);
    if is_override { ov } else { def }
}

fn im_format_status(
    locale: &str,
    channel_name: &str,
    channel_kind: &str,
    cur_sid: &str,
    model_label: &str,
    model_tag: &str,
    ws_display: &str,
) -> String {
    let lang_name = im_locale_display_name(locale);
    im_fmt(locale, ["Channel: {channel_name} ({channel_kind})\nSession: {cur_sid}\nModel: {model_label} ({model_tag})\nLanguage: {lang_name} ({locale})\nWorkspace: {ws_display}", "渠道：{channel_name} ({channel_kind})\n会话：{cur_sid}\n模型：{model_label}（{model_tag}）\n语言：{lang_name} ({locale})\n工作区：{ws_display}", "頻道：{channel_name} ({channel_kind})\n工作階段：{cur_sid}\n模型：{model_label}（{model_tag}）\n語言：{lang_name} ({locale})\n工作區：{ws_display}", "チャンネル：{channel_name} ({channel_kind})\nセッション：{cur_sid}\nモデル：{model_label}（{model_tag}）\n言語：{lang_name} ({locale})\nワークスペース：{ws_display}", "채널: {channel_name} ({channel_kind})\n세션: {cur_sid}\n모델: {model_label} ({model_tag})\n언어: {lang_name} ({locale})\n워크스페이스: {ws_display}", "Kanal: {channel_name} ({channel_kind})\nSitzung: {cur_sid}\nModell: {model_label} ({model_tag})\nSprache: {lang_name} ({locale})\nArbeitsbereich: {ws_display}", "Canal: {channel_name} ({channel_kind})\nSesión: {cur_sid}\nModelo: {model_label} ({model_tag})\nIdioma: {lang_name} ({locale})\nEspacio de trabajo: {ws_display}", "Canal : {channel_name} ({channel_kind})\nSession : {cur_sid}\nModèle : {model_label} ({model_tag})\nLangue : {lang_name} ({locale})\nEspace de travail : {ws_display}", "Канал: {channel_name} ({channel_kind})\nСессия: {cur_sid}\nМодель: {model_label} ({model_tag})\nЯзык: {lang_name} ({locale})\nРабочая папка: {ws_display}", "Canal: {channel_name} ({channel_kind})\nSessão: {cur_sid}\nModelo: {model_label} ({model_tag})\nIdioma: {lang_name} ({locale})\nWorkspace: {ws_display}", "القناة: {channel_name} ({channel_kind})\nالجلسة: {cur_sid}\nالنموذج: {model_label} ({model_tag})\nاللغة: {lang_name} ({locale})\nمساحة العمل: {ws_display}", "Canale: {channel_name} ({channel_kind})\nSessione: {cur_sid}\nModello: {model_label} ({model_tag})\nLingua: {lang_name} ({locale})\nArea di lavoro: {ws_display}", "चैनल: {channel_name} ({channel_kind})\nसत्र: {cur_sid}\nमॉडल: {model_label} ({model_tag})\nभाषा: {lang_name} ({locale})\nवर्कस्पेस: {ws_display}", "Saluran: {channel_name} ({channel_kind})\nSesi: {cur_sid}\nModel: {model_label} ({model_tag})\nBahasa: {lang_name} ({locale})\nRuang kerja: {ws_display}"], &[("channel_name", channel_name), ("channel_kind", channel_kind), ("cur_sid", cur_sid), ("model_label", model_label), ("model_tag", model_tag), ("lang_name", lang_name), ("locale", locale), ("ws_display", ws_display)])
}

fn im_format_lang_info(locale: &str) -> String {
    let (lang_name, supported) = (im_locale_display_name(locale), SUPPORTED_IM_LOCALES.join(", "));
    im_fmt(locale, ["Current language: {lang_name} ({locale})\nSupported languages: {supported}\nUsage: /lang <code> (e.g. /lang zh-Hans, /lang ja) or /lang default to reset", "当前语言：{lang_name} ({locale})\n支持语言：{supported}\n用法：/lang <语言代码>（例如 /lang en、/lang ja）或 /lang default 恢复默认", "目前語言：{lang_name} ({locale})\n支援語言：{supported}\n用法：/lang <語言代碼>（例如 /lang en、/lang ja）或 /lang default 恢復預設", "現在の言語：{lang_name} ({locale})\n対応言語：{supported}\n使い方：/lang <言語コード>（例：/lang en、/lang zh-Hans）または /lang default で既定に戻す", "현재 언어: {lang_name} ({locale})\n지원 언어: {supported}\n사용법: /lang <언어코드> (예: /lang en, /lang zh-Hans) 또는 /lang default 로 기본값 복원", "Aktuelle Sprache: {lang_name} ({locale})\nUnterstützte Sprachen: {supported}\nVerwendung: /lang <Code> (z. B. /lang en, /lang zh-Hans) oder /lang default zum Zurücksetzen", "Idioma actual: {lang_name} ({locale})\nIdiomas admitidos: {supported}\nUso: /lang <código> (p. ej. /lang en, /lang zh-Hans) o /lang default para restablecer", "Langue actuelle : {lang_name} ({locale})\nLangues prises en charge : {supported}\nUtilisation : /lang <code> (ex. /lang en, /lang zh-Hans) ou /lang default pour réinitialiser", "Текущий язык: {lang_name} ({locale})\nПоддерживаемые языки: {supported}\nИспользование: /lang <код> (напр. /lang en, /lang zh-Hans) или /lang default для сброса", "Idioma atual: {lang_name} ({locale})\nIdiomas compatíveis: {supported}\nUso: /lang <code> (ex.: /lang zh-Hans, /lang ja) ou /lang default para redefinir", "اللغة الحالية: {lang_name} ({locale})\nاللغات المدعومة: {supported}\nالاستخدام: /lang <code> (مثلاً /lang zh-Hans، /lang ja) أو /lang default لإعادة التعيين", "Lingua attuale: {lang_name} ({locale})\nLingue supportate: {supported}\nUso: /lang <code> (es. /lang zh-Hans, /lang ja) oppure /lang default per ripristinare", "वर्तमान भाषा: {lang_name} ({locale})\nसमर्थित भाषाएँ: {supported}\nउपयोग: /lang <code> (जैसे /lang zh-Hans, /lang ja) या रीसेट के लिए /lang default", "Bahasa saat ini: {lang_name} ({locale})\nBahasa yang didukung: {supported}\nPenggunaan: /lang <code> (mis. /lang zh-Hans, /lang ja) atau /lang default untuk mengatur ulang"], &[("lang_name", lang_name), ("locale", locale), ("supported", &supported)])
}

fn im_format_lang_switched(new_locale: &str, is_reset: bool) -> String {
    let templates = if is_reset {
        ["Reset language to default: {lang_name} ({new_locale})", "已恢复默认语言：{lang_name} ({new_locale})", "已恢復預設語言：{lang_name} ({new_locale})", "既定の言語に戻しました：{lang_name} ({new_locale})", "기본 언어로 복원했습니다: {lang_name} ({new_locale})", "Auf Standardsprache zurückgesetzt: {lang_name} ({new_locale})", "Idioma restablecido al predeterminado: {lang_name} ({new_locale})", "Langue réinitialisée par défaut : {lang_name} ({new_locale})", "Язык сброшен по умолчанию: {lang_name} ({new_locale})", "Idioma redefinido para o padrão: {lang_name} ({new_locale})", "تمت إعادة تعيين اللغة إلى الافتراضية: {lang_name} ({new_locale})", "Lingua reimpostata su predefinita: {lang_name} ({new_locale})", "भाषा डिफ़ॉल्ट पर रीसेट की गई: {lang_name} ({new_locale})", "Bahasa diatur ulang ke default: {lang_name} ({new_locale})"]
    } else {
        ["Switched language to: {lang_name} ({new_locale})", "已切换语言为：{lang_name} ({new_locale})", "已切換語言為：{lang_name} ({new_locale})", "言語を切り替えました：{lang_name} ({new_locale})", "언어가 전환되었습니다: {lang_name} ({new_locale})", "Sprache gewechselt zu: {lang_name} ({new_locale})", "Idioma cambiado a: {lang_name} ({new_locale})", "Langue changée pour : {lang_name} ({new_locale})", "Язык переключён на: {lang_name} ({new_locale})", "Idioma alterado para: {lang_name} ({new_locale})", "تم تبديل اللغة إلى: {lang_name} ({new_locale})", "Lingua cambiata in: {lang_name} ({new_locale})", "भाषा बदली गई: {lang_name} ({new_locale})", "Bahasa diubah ke: {lang_name} ({new_locale})"]
    };
    im_fmt(new_locale, templates, &[("lang_name", im_locale_display_name(new_locale)), ("new_locale", new_locale)])
}

fn im_format_lang_invalid(locale: &str, arg: &str) -> String {
    let supported = SUPPORTED_IM_LOCALES.join(", ");
    im_fmt(locale, ["Unsupported language '{arg}'. Available: {supported} (or default)", "不支持的语言「{arg}」。可选：{supported}（或 default）", "不支援的語言「{arg}」。可選：{supported}（或 default）", "未対応の言語「{arg}」です。指定可能：{supported}（または default）", "지원하지 않는 언어 '{arg}'입니다. 사용 가능: {supported} (또는 default)", "Nicht unterstützte Sprache '{arg}'. Verfügbar: {supported} (oder default)", "Idioma no admitido '{arg}'. Opciones: {supported} (o default)", "Langue non prise en charge « {arg} ». Options : {supported} (ou default)", "Неподдерживаемый язык «{arg}». Доступно: {supported} (или default)", "Idioma não suportado '{arg}'. Disponíveis: {supported} (ou default)", "لغة غير مدعومة '{arg}'. المتاح: {supported} (أو default)", "Lingua non supportata '{arg}'. Disponibili: {supported} (o default)", "असमर्थित भाषा '{arg}'। उपलब्ध: {supported} (या default)", "Bahasa tidak didukung '{arg}'. Tersedia: {supported} (atau default)"], &[("arg", arg), ("supported", &supported)])
}

fn im_format_model_list(
    locale: &str,
    active_route: &ModelRouteConfig,
    active_matched: Option<&ImAvailableModel>,
    is_override: bool,
    models: &[ImAvailableModel],
) -> String {
    let active_name = active_matched.map_or(active_route.model.as_str(), |m| m.display_name.as_str());
    let active_provider = active_matched.map_or(active_route.connection_id.as_str(), |m| m.provider.as_str());
    let tag = im_model_source_tag(locale, is_override);
    let mut lines = vec![im_fmt(locale, ["Active model: {active_name} ({active_provider} · {tag})", "当前模型：{active_name}（{active_provider} · {tag}）", "目前模型：{active_name}（{active_provider} · {tag}）", "現在のモデル：{active_name}（{active_provider} · {tag}）", "현재 모델: {active_name} ({active_provider} · {tag})", "Aktives Modell: {active_name} ({active_provider} · {tag})", "Modelo activo: {active_name} ({active_provider} · {tag})", "Modèle actif : {active_name} ({active_provider} · {tag})", "Активная модель: {active_name} ({active_provider} · {tag})", "Modelo ativo: {active_name} ({active_provider} · {tag})", "النموذج النشط: {active_name} ({active_provider} · {tag})", "Modello attivo: {active_name} ({active_provider} · {tag})", "सक्रिय मॉडल: {active_name} ({active_provider} · {tag})", "Model aktif: {active_name} ({active_provider} · {tag})"], &[("active_name", active_name), ("active_provider", active_provider), ("tag", tag)])];
    if !models.is_empty() {
        lines.push(im_t(locale, ["Available models:", "可用模型：", "可用模型：", "利用可能なモデル：", "사용 가능한 모델:", "Verfügbare Modelle:", "Modelos disponibles:", "Modèles disponibles :", "Доступные модели:", "Modelos disponíveis:", "النماذج المتاحة:", "Modelli disponibili:", "उपलब्ध मॉडल:", "Model yang tersedia:"]).to_string());
    }
    for (i, m) in models.iter().take(25).enumerate() {
        let marker = if m.connection_id == active_route.connection_id && m.model_id == active_route.model { "* " } else { "  " };
        if m.display_name == m.model_id {
            lines.push(format!("{marker}{}. {} ({})", i + 1, m.model_id, m.provider));
        } else {
            lines.push(format!("{marker}{}. {} [{}] ({})", i + 1, m.display_name, m.model_id, m.provider));
        }
    }
    if models.len() > 25 {
        lines.push(im_more_items_text(locale, models.len() - 25));
    }
    lines.push(im_t(locale, ["Usage: /model <index|model_id> to switch, or /model default to reset", "用法：/model <编号|模型ID> 切换模型，或 /model default 恢复默认", "用法：/model <編號|模型ID> 切換模型，或 /model default 恢復預設", "使い方：/model <番号|モデルID> で切替、または /model default で既定に戻す", "사용법: /model <번호|모델ID> 로 전환 또는 /model default 로 기본값 복원", "Verwendung: /model <Nr|Modell-ID> zum Wechseln oder /model default zum Zurücksetzen", "Uso: /model <nº|ID> para cambiar o /model default para restablecer", "Utilisation : /model <n°|ID> pour changer ou /model default pour réinitialiser", "Использование: /model <№|ID> для переключения или /model default для сброса", "Uso: /model <index|model_id> para trocar, ou /model default para redefinir", "الاستخدام: /model <index|model_id> للتبديل، أو /model default لإعادة التعيين", "Uso: /model <index|model_id> per cambiare, oppure /model default per reimpostare", "उपयोग: बदलने के लिए /model <index|model_id>, या रीसेट करने के लिए /model default", "Penggunaan: /model <index|model_id> untuk beralih, atau /model default untuk mengatur ulang"]).to_string());
    lines.join("\n")
}

fn im_more_items_text(locale: &str, more: usize) -> String {
    im_fmt(locale, ["… and {more} more.", "… 还有 {more} 项。", "… 還有 {more} 項。", "… 他 {more} 件。", "… 외 {more}개.", "… und {more} weitere.", "… y {more} más.", "… et {more} autres.", "… и ещё {more}.", "… e mais {more}.", "… و{more} أخرى.", "… e altri {more}.", "… और {more} अन्य।", "… dan {more} lainnya."], &[("more", &more.to_string())])
}

fn is_ascii_command_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Answers the commands of `nola_types::commands` that work in messaging
/// channels, without a model.
pub fn try_handle_im_slash_command(
    store: &Store,
    channel: &MessagingChannel,
    thread_id: &str,
    default_workspace: &Path,
    current_route: &ModelRouteConfig,
    text: &str,
) -> Option<String> {
    try_handle_im_slash_command_inner(store, channel, thread_id, default_workspace, current_route, text, 0)
}

fn try_handle_im_slash_command_inner(
    store: &Store,
    channel: &MessagingChannel,
    thread_id: &str,
    default_workspace: &Path,
    current_route: &ModelRouteConfig,
    text: &str,
    depth: u8,
) -> Option<String> {
    let trimmed = text.trim();
    let after_slash = trimmed.strip_prefix('/').or_else(|| trimmed.strip_prefix('／'))?;
    let ImThreadContext { session_id: cur_sid, workspace: cur_ws, binding: existing_binding } =
        match im_thread_context(store, &channel.id, thread_id, default_workspace) {
            Ok(thread) => thread,
            Err(_) => {
                let locale = resolve_im_locale(None, &channel.kind);
                return Some(im_t(locale, ["Could not load conversation settings. Try again.", "无法读取会话设置，请重试。", "無法讀取工作階段設定，請重試。", "セッション設定を読み込めません。もう一度お試しください。", "세션 설정을 읽을 수 없습니다. 다시 시도하세요.", "Sitzungseinstellungen konnten nicht geladen werden. Bitte erneut versuchen.", "No se pudo leer la configuración de la sesión. Inténtalo de nuevo.", "Impossible de lire les paramètres de la session. Réessayez.", "Не удалось прочитать настройки сеанса. Повторите попытку.", "Não foi possível carregar as configurações da conversa. Tente novamente.", "تعذر تحميل إعدادات المحادثة. حاول مرة أخرى.", "Impossibile caricare le impostazioni della conversazione. Riprova.", "बातचीत सेटिंग्स लोड नहीं हो सकीं। फिर से प्रयास करें।", "Tidak dapat memuat pengaturan percakapan. Coba lagi."]).to_owned());
            }
        };
    let locale = resolve_im_locale(existing_binding.as_ref(), &channel.kind);

    let rest_trimmed = after_slash.trim_start();
    if rest_trimmed.is_empty() {
        return Some(im_slash_command_menu(locale));
    }
    let mut parts = rest_trimmed.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next().unwrap_or("");
    if raw_cmd.contains('/') || raw_cmd.contains('／') {
        return None;
    }
    let cmd_name = raw_cmd.split('@').next().unwrap_or(raw_cmd).to_ascii_lowercase();
    let arg = parts.next().map(str::trim).unwrap_or("");
    let cmd = format!("/{cmd_name}");

    let saved_root = existing_binding.as_ref().and_then(|b| b.workspace_root.clone());
    if matches!(cmd.as_str(), "/skills" | "/tools") && !cur_ws.is_dir() {
        return Some(im_directory_missing(locale, &cur_ws));
    }
    let cur_locale_override = existing_binding.as_ref().and_then(|b| b.locale.clone());
    let cur_model_override = existing_binding.as_ref().and_then(|b| b.model_override.clone());
    let save_binding = |sid: String, ws: Option<String>, loc: Option<String>, model: Option<String>| {
        let binding = ImThreadBinding {
            session_id: sid,
            workspace_root: ws,
            locale: loc,
            model_override: model,
            updated_at_ms: now_ms(),
        };
        save_im_thread_binding(store, &channel.id, thread_id, &binding, cmd == "/workspace").map(|()| binding)
    };
    let cur_ws_str = || cur_ws.to_string_lossy().into_owned();

    let Some(command) = find_slash_command(&cmd, MESSAGES) else {
        return is_ascii_command_token(&cmd_name).then(|| im_unknown_command_text(locale, &cmd));
    };
    match command.name {
        "/help" => {
            if arg.is_empty() || depth >= 2 {
                Some(im_slash_command_menu(locale))
            } else {
                let unwrapped = if arg.starts_with('/') || arg.starts_with('／') { arg.to_string() } else { format!("/{arg}") };
                try_handle_im_slash_command_inner(store, channel, thread_id, default_workspace, current_route, &unwrapped, depth + 1)
                    .or_else(|| Some(im_unknown_command_text(locale, arg)))
            }
        }
        "/status" => {
            let (eff_route, matched, is_override) = resolve_im_effective_model_route(store, None, current_route, cur_model_override.as_deref());
            let model_label = match matched {
                Some(ref m) => format!("{} ({})", m.display_name, m.provider),
                None => format!("{} ({})", eff_route.model, eff_route.connection_id),
            };
            Some(im_format_status(locale, &channel.name, &channel.kind, &cur_sid, &model_label, im_model_source_tag(locale, is_override), &cur_ws.display().to_string()))
        }
        "/lang" => {
            if arg.is_empty() {
                return Some(im_format_lang_info(locale));
            }
            let (next_loc, is_reset) = if is_reset_keyword(arg) {
                (None, true)
            } else if let Some(loc) = normalize_im_locale(arg) {
                (Some(loc.to_string()), false)
            } else {
                return Some(im_format_lang_invalid(locale, arg));
            };
            match save_binding(cur_sid, saved_root, next_loc, cur_model_override) {
                Ok(binding) => {
                    let resolved = resolve_im_locale(Some(&binding), &channel.kind);
                    Some(im_format_lang_switched(resolved, is_reset))
                }
                Err(e) => Some(im_fmt(locale, ["Failed to save language setting: {e}", "保存语言设置失败：{e}", "儲存語言設定失敗：{e}", "言語設定の保存に失敗しました：{e}", "언어 설정 저장 실패: {e}", "Spracheinstellung konnte nicht gespeichert werden: {e}", "Error al guardar el idioma: {e}", "Échec de l'enregistrement de la langue : {e}", "Не удалось сохранить язык: {e}", "Falha ao salvar a configuração de idioma: {e}", "فشل حفظ إعداد اللغة: {e}", "Impossibile salvare l'impostazione della lingua: {e}", "भाषा सेटिंग सहेजने में विफल: {e}", "Gagal menyimpan pengaturan bahasa: {e}"], &[("e", &e)])),
            }
        }
        "/model" => {
            let models = list_im_available_models(store, current_route);
            if arg.is_empty() {
                let (eff_route, matched, is_override) = resolve_im_effective_model_route(store, None, current_route, cur_model_override.as_deref());
                return Some(im_format_model_list(locale, &eff_route, matched.as_ref(), is_override, &models));
            }
            if is_reset_keyword(arg) {
                return match save_binding(cur_sid, saved_root, cur_locale_override, None) {
                    Ok(_) => Some(im_fmt(locale, ["Reverted to default model: {def_model} ({def_prov})", "已恢复默认模型：{def_model}（{def_prov}）", "已恢復預設模型：{def_model}（{def_prov}）", "既定のモデルに戻しました：{def_model}（{def_prov}）", "기본 모델로 복원했습니다: {def_model} ({def_prov})", "Auf Standardmodell zurückgesetzt: {def_model} ({def_prov})", "Restablecido al modelo predeterminado: {def_model} ({def_prov})", "Modèle réinitialisé par défaut : {def_model} ({def_prov})", "Модель сброшена по умолчанию: {def_model} ({def_prov})", "Revertido para o modelo padrão: {def_model} ({def_prov})", "تمت العودة إلى النموذج الافتراضي: {def_model} ({def_prov})", "Ripristinato il modello predefinito: {def_model} ({def_prov})", "डिफ़ॉल्ट मॉडल पर वापस लौटा: {def_model} ({def_prov})", "Dikembalikan ke model default: {def_model} ({def_prov})"], &[("def_model", &current_route.model), ("def_prov", &current_route.connection_id)])),
                    Err(e) => Some(im_fmt(locale, ["Failed to reset model: {e}", "重置模型失败：{e}", "重設模型失敗：{e}", "モデルのリセットに失敗しました：{e}", "모델 초기화 실패: {e}", "Modell konnte nicht zurückgesetzt werden: {e}", "Error al restablecer el modelo: {e}", "Échec de la réinitialisation du modèle : {e}", "Не удалось сбросить модель: {e}", "Falha ao redefinir o modelo: {e}", "فشل إعادة تعيين النموذج: {e}", "Impossibile reimpostare il modello: {e}", "मॉडल रीसेट करने में विफल: {e}", "Gagal mengatur ulang model: {e}"], &[("e", &e)])),
                };
            }
            match match_im_model_selector(&models, arg) {
                ImModelMatch::Found(chosen) => match save_binding(cur_sid, saved_root, cur_locale_override, Some(chosen.id.clone())) {
                    Ok(_) => Some(im_fmt(locale, ["Switched model to: {0} ({1})", "已切换模型为：{0}（{1}）", "已切換模型為：{0}（{1}）", "モデルを切り替えました：{0}（{1}）", "모델이 전환되었습니다: {0} ({1})", "Modell gewechselt zu: {0} ({1})", "Modelo cambiado a: {0} ({1})", "Modèle changé pour : {0} ({1})", "Модель переключена на: {0} ({1})", "Modelo alterado para: {0} ({1})", "تم تبديل النموذج إلى: {0} ({1})", "Modello cambiato in: {0} ({1})", "मॉडल बदला गया: {0} ({1})", "Model diubah ke: {0} ({1})"], &[("0", &chosen.display_name), ("1", &chosen.provider)])),
                    Err(e) => Some(im_fmt(locale, ["Failed to switch model: {e}", "切换模型失败：{e}", "切換模型失敗：{e}", "モデルの切替に失敗しました：{e}", "모델 전환 실패: {e}", "Modellwechsel fehlgeschlagen: {e}", "Error al cambiar de modelo: {e}", "Échec du changement de modèle : {e}", "Не удалось переключить модель: {e}", "Falha ao alternar modelo: {e}", "فشل تبديل النموذج: {e}", "Impossibile cambiare modello: {e}", "मॉडल बदलने में विफल: {e}", "Gagal beralih model: {e}"], &[("e", &e)])),
                },
                ImModelMatch::Ambiguous(n) => Some(im_fmt(locale, ["Ambiguous model '{arg}' matched {n} models. Provide a more specific ID or use the number from /model.", "「{arg}」匹配到 {n} 个模型，请输入更完整的模型 ID 或直接发送 /model 查看编号。", "「{arg}」符合 {n} 個模型，請輸入更完整的模型 ID 或執行 /model 檢視編號。", "「{arg}」は {n} 件のモデルに一致しました。より詳しい ID または /model の番号を指定してください。", "'{arg}'에 {n}개의 모델이 일치합니다. 더 정확한 ID나 /model 의 번호를 입력하세요.", "'{arg}' passt auf {n} Modelle. Bitte genauer angeben oder Nummer aus /model nutzen.", "'{arg}' coincide con {n} modelos. Sé más específico o usa el número de /model.", "« {arg} » correspond à {n} modèles. Précisez l'ID ou utilisez le numéro de /model.", "«{arg}» соответствует {n} моделям. Уточните ID или укажите номер из /model.", "O modelo ambíguo '{arg}' correspondeu a {n} modelos. Forneça um ID mais específico ou use o número de /model.", "النموذج الغامض '{arg}' طابق {n} نماذج. قدّم معرّفًا أكثر تحديدًا أو استخدم الرقم من /model.", "Il modello ambiguo '{arg}' corrisponde a {n} modelli. Fornisci un ID più specifico o usa il numero da /model.", "अस्पष्ट मॉडल '{arg}' {n} मॉडलों से मेल खाया। अधिक विशिष्ट ID दें या /model से संख्या का उपयोग करें।", "Model ambigu '{arg}' cocok dengan {n} model. Berikan ID yang lebih spesifik atau gunakan nomor dari /model."], &[("arg", arg), ("n", &n.to_string())])),
                ImModelMatch::NotFound => Some(im_fmt(locale, ["Model '{arg}' not found. Run /model to list available models.", "未找到模型「{arg}」。请发送 /model 查看可用模型列表。", "找不到模型「{arg}」。請傳送 /model 檢視可用模型清單。", "モデル「{arg}」が見つかりません。/model で利用可能なモデル一覧を確認してください。", "모델 '{arg}'을(를) 찾을 수 없습니다. /model 로 사용 가능한 모델 목록을 확인하세요.", "Modell '{arg}' nicht gefunden. Nutze /model für verfügbare Modelle.", "Modelo '{arg}' no encontrado. Usa /model para ver los modelos disponibles.", "Modèle « {arg} » introuvable. Utilisez /model pour lister les modèles disponibles.", "Модель «{arg}» не найдена. Отправьте /model для списка доступных моделей.", "Modelo '{arg}' não encontrado. Execute /model para listar os modelos disponíveis.", "النموذج '{arg}' غير موجود. شغّل /model لعرض النماذج المتاحة.", "Modello '{arg}' non trovato. Esegui /model per elencare i modelli disponibili.", "मॉडल '{arg}' नहीं मिला। उपलब्ध मॉडल देखने के लिए /model चलाएँ।", "Model '{arg}' tidak ditemukan. Jalankan /model untuk melihat daftar model yang tersedia."], &[("arg", arg)])),
            }
        }
        "/new" => {
            let short: String = new_id().chars().take(8).collect();
            let next_sid = format!("{}_{}", default_channel_session_id(&channel.id, thread_id), short);
            match save_binding(next_sid.clone(), Some(cur_ws_str()), cur_locale_override, cur_model_override) {
                Ok(_) => Some(im_fmt(locale, ["Started new session: {next_sid}\nWorkspace: {0}", "已开启新会话：{next_sid}\n工作区：{0}", "已開啟新工作階段：{next_sid}\n工作區：{0}", "新しいセッションを開始しました：{next_sid}\nワークスペース：{0}", "새 세션을 시작했습니다: {next_sid}\n워크스페이스: {0}", "Neue Sitzung gestartet: {next_sid}\nArbeitsbereich: {0}", "Nueva sesión iniciada: {next_sid}\nEspacio de trabajo: {0}", "Nouvelle session démarrée : {next_sid}\nEspace de travail : {0}", "Начата новая сессия: {next_sid}\nРабочая папка: {0}", "Nova sessão iniciada: {next_sid}\\nWorkspace: {0}", "بدأت جلسة جديدة: {next_sid}\\nمساحة العمل: {0}", "Nuova sessione avviata: {next_sid}\\nArea di lavoro: {0}", "नया सत्र शुरू हुआ: {next_sid}\\nवर्कस्पेस: {0}", "Sesi baru dimulai: {next_sid}\\nRuang kerja: {0}"], &[("next_sid", &next_sid), ("0", &cur_ws.display().to_string())])),
                Err(e) => Some(im_fmt(locale, ["Failed to start new session: {e}", "开启新会话失败：{e}", "開啟新工作階段失敗：{e}", "新しいセッションの開始に失敗しました：{e}", "새 세션 시작 실패: {e}", "Neue Sitzung konnte nicht gestartet werden: {e}", "Error al iniciar nueva sesión: {e}", "Échec du démarrage d'une nouvelle session : {e}", "Не удалось начать новую сессию: {e}", "Falha ao iniciar nova sessão: {e}", "فشل بدء جلسة جديدة: {e}", "Impossibile avviare una nuova sessione: {e}", "नया सत्र शुरू करने में विफल: {e}", "Gagal memulai sesi baru: {e}"], &[("e", &e)])),
            }
        }
        "/resume" if arg.is_empty() => {
            let sessions = store.list_root_sessions(10).unwrap_or_default();
            if sessions.is_empty() {
                return Some(im_t(locale, ["No saved sessions yet. Send a message or run /new.", "暂无已保存的会话。发送消息或运行 /new 开启新会话。", "尚無已儲存的工作階段。傳送訊息或執行 /new 開啟新工作階段。", "保存されたセッションはまだありません。メッセージを送信するか /new を実行してください。", "저장된 세션이 없습니다. 메시지를 보내거나 /new 를 실행하세요.", "Noch keine gespeicherten Sitzungen. Sende eine Nachricht oder /new.", "Aún no hay sesiones guardadas. Envía un mensaje o ejecuta /new.", "Aucune session enregistrée. Envoyez un message ou exécutez /new.", "Сохранённых сессий пока нет. Отправьте сообщение или выполните /new.", "Ainda não há sessões salvas. Envie uma mensagem ou execute /new.", "لا توجد جلسات محفوظة بعد. أرسل رسالة أو شغّل /new.", "Ancora nessuna sessione salvata. Invia un messaggio o esegui /new.", "अभी तक कोई सत्र सहेजा नहीं गया है। संदेश भेजें या /new चलाएं।", "Belum ada sesi tersimpan. Kirim pesan atau jalankan /new."]).to_string());
            }
            let mut lines = vec![im_t(locale, ["Recent sessions (use `/resume <id>` to switch):", "最近会话（使用 /resume <id> 切换）：", "最近工作階段（使用 /resume <id> 切換）：", "最近のセッション（/resume <id> で切替）：", "최근 세션 (/resume <id> 로 전환):", "Letzte Sitzungen (/resume <id> zum Wechseln):", "Sesiones recientes (usa /resume <id> para cambiar):", "Sessions récentes (utilisez /resume <id> pour basculer) :", "Недавние сессии (/resume <id> для переключения):", "Sessões recentes (use `/resume <id>` para alternar):", "الجلسات الأخيرة (استخدم `/resume <id>` للتبديل):", "Sessioni recenti (usa `/resume <id>` per cambiare):", "हाल के सत्र (स्विच करने के लिए `/resume <id>` का उपयोग करें):", "Sesi terbaru (gunakan `/resume <id>` untuk beralih):"]).to_string()];
            let untitled = im_untitled_label(locale);
            for s in sessions {
                let marker = if s.id == cur_sid { "* " } else { "  " };
                let title = if s.title.trim().is_empty() { untitled } else { s.title.trim() };
                lines.push(format!("{marker}{} · {title}", s.id.chars().take(12).collect::<String>()));
            }
            Some(lines.join("\n"))
        }
        "/resume" => {
            let target = match store.get_session(arg).ok().flatten() {
                Some(s) => Some(s),
                None => {
                    let matches: Vec<_> = store.list_root_sessions(50).unwrap_or_default().into_iter().filter(|s| s.id.starts_with(arg)).collect();
                    if matches.len() > 1 {
                        return Some(im_fmt(locale, ["Ambiguous prefix '{arg}' matched {n} sessions. Please provide more characters.", "前缀「{arg}」匹配到 {n} 个会话，请提供更多字符。", "前綴「{arg}」符合 {n} 個工作階段，請提供更多字元。", "先頭「{arg}」は {n} 件のセッションに一致しました。もう少し長く指定してください。", "접두사 '{arg}'에 {n}개의 세션이 일치합니다. 더 많은 문자를 입력하세요.", "Präfix '{arg}' passt auf {n} Sitzungen. Bitte mehr Zeichen angeben.", "El prefijo '{arg}' coincide con {n} sesiones. Proporciona más caracteres.", "Le préfixe « {arg} » correspond à {n} sessions. Veuillez préciser.", "Префикс «{arg}» соответствует {n} сессиям. Укажите больше символов.", "O prefixo ambíguo '{arg}' correspondeu a {n} sessões. Forneça mais caracteres.", "البادئة الغامضة '{arg}' طابقت {n} جلسات. يُرجى إدخال المزيد من الأحرف.", "Il prefisso ambiguo '{arg}' corrisponde a {n} sessioni. Inserisci più caratteri.", "अस्पष्ट उपसर्ग '{arg}' {n} सत्रों से मेल खाया। कृपया अधिक अक्षर दर्ज करें।", "Prefiks ambigu '{arg}' cocok dengan {n} sesi. Harap masukkan lebih banyak karakter."], &[("arg", arg), ("n", &matches.len().to_string())]));
                    }
                    matches.into_iter().next()
                }
            };
            let Some(sess) = target else {
                return Some(im_fmt(locale, ["Session '{arg}' not found. Run /resume to list available sessions.", "未找到会话「{arg}」。请运行 /resume 查看可用会话。", "找不到工作階段「{arg}」。請執行 /resume 檢視可用工作階段。", "セッション「{arg}」が見つかりません。/resume で一覧を確認してください。", "세션 '{arg}'을(를) 찾을 수 없습니다. /resume 로 목록을 확인하세요.", "Sitzung '{arg}' nicht gefunden. Nutze /resume für verfügbare Sitzungen.", "Sesión '{arg}' no encontrada. Ejecuta /resume para listar sesiones.", "Session « {arg} » introuvable. Exécutez /resume pour la liste.", "Сессия «{arg}» не найдена. Выполните /resume для списка сессий.", "Sessão '{arg}' não encontrada. Execute /resume para listar as sessões disponíveis.", "لم يتم العثور على الجلسة '{arg}'. شغّل /resume لسرد الجلسات المتاحة.", "Sessione '{arg}' non trovata. Esegui /resume per elencare le sessioni disponibili.", "सत्र '{arg}' नहीं मिला। उपलब्ध सत्र सूचीबद्ध करने के लिए /resume चलाएँ।", "Sesi '{arg}' tidak ditemukan. Jalankan /resume untuk melihat sesi yang tersedia."], &[("arg", arg)]));
            };
            let next_ws = if sess.workspace_root.is_empty() { cur_ws_str() } else { sess.workspace_root.clone() };
            if !Path::new(&next_ws).is_dir() {
                return Some(im_directory_missing(locale, Path::new(&next_ws)));
            }
            let title = if sess.title.trim().is_empty() { im_untitled_label(locale) } else { sess.title.trim() };
            match save_binding(sess.id.clone(), Some(next_ws.clone()), cur_locale_override, cur_model_override) {
                Ok(_) => Some(im_fmt(locale, ["Switched to session: {0} ({title})\nWorkspace: {next_ws}", "已切换会话：{0}（{title}）\n工作区：{next_ws}", "已切換工作階段：{0}（{title}）\n工作區：{next_ws}", "セッションを切り替えました：{0}（{title}）\nワークスペース：{next_ws}", "세션 전환됨: {0} ({title})\n워크스페이스: {next_ws}", "Zu Sitzung gewechselt: {0} ({title})\nArbeitsbereich: {next_ws}", "Cambiado a sesión: {0} ({title})\nEspacio de trabajo: {next_ws}", "Basculé vers la session : {0} ({title})\nEspace de travail : {next_ws}", "Переключено на сессию: {0} ({title})\nРабочая папка: {next_ws}", "Alternado para a sessão: {0} ({title})\\nWorkspace: {next_ws}", "تم التبديل إلى الجلسة: {0} ({title})\\nمساحة العمل: {next_ws}", "Passato alla sessione: {0} ({title})\\nArea di lavoro: {next_ws}", "सत्र बदला गया: {0} ({title})\\nवर्कस्पेस: {next_ws}", "Beralih ke sesi: {0} ({title})\\nRuang kerja: {next_ws}"], &[("0", &sess.id), ("title", title), ("next_ws", &next_ws)])),
                Err(e) => Some(im_fmt(locale, ["Failed to switch session: {e}", "切换会话失败：{e}", "切換工作階段失敗：{e}", "セッションの切替に失敗しました：{e}", "세션 전환 실패: {e}", "Sitzungswechsel fehlgeschlagen: {e}", "Error al cambiar de sesión: {e}", "Échec du changement de session : {e}", "Не удалось переключить сессию: {e}", "Falha ao alternar sessão: {e}", "فشل تبديل الجلسة: {e}", "Impossibile cambiare sessione: {e}", "सत्र बदलने में विफल: {e}", "Gagal beralih sesi: {e}"], &[("e", &e)])),
            }
        }
        "/history" => {
            let count = arg.split_whitespace().next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(10).clamp(1, 30);
            let events = read_recent_session_events(store, &cur_sid, 2000);
            let mut items = extract_channel_messages_from_events(&events, &channel.id);
            if items.is_empty() {
                return Some(im_fmt(locale, ["No messages in current session ({cur_sid}) yet.", "当前会话（{cur_sid}）暂无消息记录。", "目前工作階段（{cur_sid}）尚無訊息記錄。", "現在のセッション（{cur_sid}）にはまだメッセージがありません。", "현재 세션({cur_sid})에 메시지가 아직 없습니다.", "Noch keine Nachrichten in der aktuellen Sitzung ({cur_sid}).", "Aún no hay mensajes en la sesión actual ({cur_sid}).", "Aucun message dans la session actuelle ({cur_sid}) pour l'instant.", "В текущей сессии ({cur_sid}) пока нет сообщений.", "Ainda não há mensagens na sessão atual ({cur_sid}).", "لا توجد رسائل في الجلسة الحالية ({cur_sid}) بعد.", "Ancora nessun messaggio nella sessione corrente ({cur_sid}).", "वर्तमान सत्र ({cur_sid}) में अभी तक कोई संदेश नहीं है।", "Belum ada pesan di sesi saat ini ({cur_sid})."], &[("cur_sid", &cur_sid)]));
            }
            if items.len() > count {
                items.drain(..items.len() - count);
            }
            let user_fallback = im_t(locale, ["User", "用户", "用户", "ユーザー", "사용자", "Benutzer", "Usuario", "Utilisateur", "Пользователь", "Usuário", "المستخدم", "Utente", "उपयोगकर्ता", "Pengguna"]);
            let mut lines = vec![im_fmt(locale, ["Last {n} message(s) in {cur_sid}:", "会话 {cur_sid} 最近 {n} 条消息：", "工作階段 {cur_sid} 最近 {n} 則訊息：", "{cur_sid} の直近 {n} 件のメッセージ：", "{cur_sid}의 최근 메시지 {n}개:", "Letzte {n} Nachricht(en) in {cur_sid}:", "Último(s) {n} mensaje(s) en {cur_sid}:", "{n} dernier(s) message(s) dans {cur_sid} :", "Последние {n} сообщений в {cur_sid}:", "Última(s) {n} mensagem(ns) em {cur_sid}:", "آخر {n} رسالة (رسائل) في {cur_sid}:", "Ultimi {n} messaggi in {cur_sid}:", "{cur_sid} में अंतिम {n} संदेश:", "{n} pesan terakhir di {cur_sid}:"], &[("cur_sid", &cur_sid), ("n", &items.len().to_string())])];
            for item in items {
                let role = if item.direction == "inbound" {
                    if item.sender.is_empty() { user_fallback } else { item.sender.as_str() }
                } else {
                    "Nola"
                };
                lines.push(format!("[{role}] {}", truncate_preview(&item.text, 200)));
            }
            Some(lines.join("\n"))
        }
        "/compact" => match nola_engine::compact_session_now(store, None, None, &cur_sid) {
            Ok(val) => {
                let get_u64 = |k: &str| val.get(k).and_then(Value::as_u64).unwrap_or(0).to_string();
                let (before_msgs, after_msgs, tok_before, tok_after) = (get_u64("before_messages"), get_u64("after_messages"), get_u64("tokens_before"), get_u64("tokens_after"));
                if val.get("compacted").and_then(Value::as_bool).unwrap_or(false) {
                    Some(im_fmt(locale, ["Compacted session {cur_sid}: {before_msgs} -> {after_msgs} messages, {tok_before} -> {tok_after} tokens.", "已压缩会话 {cur_sid}：{before_msgs} -> {after_msgs} 条消息，{tok_before} -> {tok_after} tokens。", "已壓縮工作階段 {cur_sid}：{before_msgs} -> {after_msgs} 則訊息，{tok_before} -> {tok_after} tokens。", "セッション {cur_sid} を圧縮しました：{before_msgs} -> {after_msgs} 件、{tok_before} -> {tok_after} トークン。", "세션 {cur_sid} 압축 완료: 메시지 {before_msgs} -> {after_msgs}, 토큰 {tok_before} -> {tok_after}.", "Sitzung {cur_sid} komprimiert: {before_msgs} -> {after_msgs} Nachrichten, {tok_before} -> {tok_after} Tokens.", "Sesión {cur_sid} compactada: {before_msgs} -> {after_msgs} mensajes, {tok_before} -> {tok_after} tokens.", "Session {cur_sid} compactée : {before_msgs} -> {after_msgs} messages, {tok_before} -> {tok_after} jetons.", "Сессия {cur_sid} сжата: {before_msgs} -> {after_msgs} сообщений, {tok_before} -> {tok_after} токенов.", "Sessão {cur_sid} compactada: {before_msgs} -> {after_msgs} mensagens, {tok_before} -> {tok_after} tokens.", "تم ضغط الجلسة {cur_sid}: {before_msgs} -> {after_msgs} رسالة، {tok_before} -> {tok_after} رمزاً.", "Sessione {cur_sid} compattata: {before_msgs} -> {after_msgs} messaggi, {tok_before} -> {tok_after} token.", "सत्र {cur_sid} संकुचित हुआ: {before_msgs} -> {after_msgs} संदेश, {tok_before} -> {tok_after} टोकन।", "Sesi {cur_sid} dipadatkan: {before_msgs} -> {after_msgs} pesan, {tok_before} -> {tok_after} token."], &[("cur_sid", &cur_sid), ("before_msgs", &before_msgs), ("after_msgs", &after_msgs), ("tok_before", &tok_before), ("tok_after", &tok_after)]))
                } else {
                    Some(im_fmt(locale, ["Session {cur_sid} did not need compaction ({before_msgs} messages, {tok_before} tokens).", "会话 {cur_sid} 暂无需压缩（{before_msgs} 条消息，{tok_before} tokens）。", "工作階段 {cur_sid} 暫無需壓縮（{before_msgs} 則訊息，{tok_before} tokens）。", "セッション {cur_sid} は圧縮不要です（{before_msgs} 件、{tok_before} トークン）。", "세션 {cur_sid}은(는) 압축이 필요하지 않습니다 ({before_msgs}개 메시지, {tok_before} 토큰).", "Sitzung {cur_sid} muss nicht komprimiert werden ({before_msgs} Nachrichten, {tok_before} Tokens).", "La sesión {cur_sid} no necesitaba compactación ({before_msgs} mensajes, {tok_before} tokens).", "La session {cur_sid} n'a pas besoin d'être compactée ({before_msgs} messages, {tok_before} jetons).", "Сессия {cur_sid} не требует сжатия ({before_msgs} сообщений, {tok_before} токенов).", "A sessão {cur_sid} não precisou de compactação ({before_msgs} mensagens, {tok_before} tokens).", "لم تحتاج الجلسة {cur_sid} إلى ضغط ({before_msgs} رسائل، {tok_before} رموز).", "La sessione {cur_sid} non necessitava di compattazione ({before_msgs} messaggi, {tok_before} token).", "सत्र {cur_sid} को कॉम्पैक्शन की आवश्यकता नहीं थी ({before_msgs} संदेश, {tok_before} टोकन)।", "Sesi {cur_sid} tidak memerlukan pemadatan ({before_msgs} pesan, {tok_before} token)."], &[("cur_sid", &cur_sid), ("before_msgs", &before_msgs), ("tok_before", &tok_before)]))
                }
            }
            Err(e) => Some(im_fmt(locale, ["Failed to compact session: {e}", "压缩会话失败：{e}", "壓縮工作階段失敗：{e}", "セッションの圧縮に失敗しました：{e}", "세션 압축 실패: {e}", "Sitzung konnte nicht komprimiert werden: {e}", "Error al compactar la sesión: {e}", "Échec du compactage de la session : {e}", "Не удалось сжать сессию: {e}", "Falha ao compactar a sessão: {e}", "فشل ضغط الجلسة: {e}", "Impossibile compattare la sessione: {e}", "सत्र कॉम्पैक्ट करने में विफल: {e}", "Gagal memadatkan sesi: {e}"], &[("e", &e.to_string())])),
        },
        "/workspace" => {
            if arg.is_empty() {
                return Some(im_fmt(locale, ["Current workspace: {0}\nUsage: /workspace <directory_path>", "当前工作区：{0}\n用法：/workspace <目录路径>", "目前工作區：{0}\n用法：/workspace <目錄路徑>", "現在のワークスペース：{0}\n使い方：/workspace <ディレクトリパス>", "현재 워크스페이스: {0}\n사용법: /workspace <디렉터리_경로>", "Aktueller Arbeitsbereich: {0}\nVerwendung: /workspace <Verzeichnispfad>", "Espacio de trabajo actual: {0}\nUso: /workspace <ruta_del_directorio>", "Espace de travail actuel : {0}\nUtilisation : /workspace <chemin_du_répertoire>", "Текущая рабочая папка: {0}\nИспользование: /workspace <путь>", "Workspace atual: {0}\nUso: /workspace <directory_path>", "مساحة العمل الحالية: {0}\nالاستخدام: /workspace <directory_path>", "Spazio di lavoro attuale: {0}\nUtilizzo: /workspace <directory_path>", "वर्तमान वर्कस्पेस: {0}\nउपयोग: /workspace <directory_path>", "Workspace saat ini: {0}\nPenggunaan: /workspace <directory_path>"], &[("0", &cur_ws.display().to_string())]));
            }
            let path = cur_ws.join(expand_tilde_path(arg));
            let Some(canon) = nola_tools::canonicalize_clean(&path).ok().filter(|path| path.is_dir()) else {
                return Some(im_directory_missing(locale, &path));
            };
            match save_binding(cur_sid, Some(canon.to_string_lossy().into_owned()), cur_locale_override, cur_model_override) {
                Ok(_) => Some(im_fmt(locale, ["Switched workspace to: {0}", "已切换工作区至：{0}", "已切換工作區至：{0}", "ワークスペースを切り替えました：{0}", "워크스페이스 전환됨: {0}", "Arbeitsbereich gewechselt zu: {0}", "Espacio de trabajo cambiado a: {0}", "Espace de travail changé pour : {0}", "Рабочая папка изменена на: {0}", "Workspace alterado para: {0}", "تم تبديل مساحة العمل إلى: {0}", "Area di lavoro cambiata in: {0}", "वर्कस्पेस बदला गया: {0}", "Ruang kerja diubah ke: {0}"], &[("0", &canon.display().to_string())])),
                Err(e) => Some(im_fmt(locale, ["Failed to switch workspace: {e}", "切换工作区失败：{e}", "切換工作區失敗：{e}", "ワークスペースの切替に失敗しました：{e}", "워크스페이스 전환 실패: {e}", "Arbeitsbereich konnte nicht gewechselt werden: {e}", "Error al cambiar el espacio de trabajo: {e}", "Échec du changement d'espace de travail : {e}", "Не удалось сменить рабочую папку: {e}", "Falha ao alternar workspace: {e}", "فشل تبديل مساحة العمل: {e}", "Impossibile cambiare spazio di lavoro: {e}", "वर्कस्पेस बदलने में विफल: {e}", "Gagal beralih workspace: {e}"], &[("e", &e)])),
            }
        }
        _ => {
            let lists = crate::command_lists::Lists { language: text_column(locale), rows: 25, detail: 80 };
            let shown = nola_store::conversation_access::bot_capabilities(store, &cur_sid).and_then(|limits| {
                let home = user_home_dir();
                let suite = || Arc::new(crate::ModulesSuite::new(store.clone(), cur_ws.clone(), home.clone()));
                match command.name {
                    "/skills" => lists.skills(store, &cur_ws, home.as_deref(), &limits),
                    "/mcp" => lists.mcp(store, &cur_ws, &limits),
                    "/memory" => lists.memory(store, arg),
                    "/goal" => lists.goals(&suite()),
                    _ => Ok(lists.tools(&suite().tool_registry().search_specs(arg))),
                }
            });
            Some(shown.unwrap_or_else(|_| im_t(locale, ["Could not read the data. Try again.", "无法读取数据，请重试。", "無法讀取資料，請重試。", "データを読み込めません。もう一度お試しください。", "데이터를 읽을 수 없습니다. 다시 시도하세요.", "Daten konnten nicht gelesen werden. Versuche es erneut.", "No se pudieron leer los datos. Inténtalo de nuevo.", "Impossible de lire les données. Réessayez.", "Не удалось прочитать данные. Повторите попытку.", "Não foi possível ler os dados. Tente novamente.", "تعذرت قراءة البيانات. حاول مرة أخرى.", "Impossibile leggere i dati. Riprova.", "डेटा पढ़ा नहीं जा सका। फिर से प्रयास करें।", "Tidak dapat membaca data. Coba lagi."]).to_owned()))
        }
    }
}

const MAX_INBOUND_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_INBOUND_VIDEO_BYTES: usize = 20 * 1024 * 1024;
const MAX_OUTBOUND_VIDEO_BYTES: usize = 50 * 1024 * 1024;
const MAX_OUTBOUND_IMAGES_PER_TURN: usize = 4;
const MAX_OUTBOUND_VIDEOS_PER_TURN: usize = 2;

fn sniff_video_mime(bytes: &[u8], name: &str) -> Option<&'static str> {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
    nola_types::media::video_mime(bytes).or(match ending.as_str() {
        "mp4" | "m4v" if bytes.get(4..8) != Some(b"ftyp") => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        _ => None,
    })
}

pub fn build_video_media_attachment(bytes: &[u8], filename: &str) -> Option<MediaAttachment> {
    if bytes.is_empty() || bytes.len() > MAX_INBOUND_VIDEO_BYTES {
        return None;
    }
    let mime_type = sniff_video_mime(bytes, filename)?.to_string();
    let sha256 = hex::encode(Sha256::digest(bytes));
    Some(MediaAttachment {
        mime_type,
        filename: filename.to_string(),
        bytes_base64: BASE64.encode(bytes),
        sha256,
        raw_bytes_len: bytes.len(),
        document: None,
    })
}

fn seen_im_messages(value: Option<Value>) -> Result<Vec<String>, StoreError> {
    Ok(value.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

/// Deduplication and access (including pairing) commit together. A duplicate
/// must not generate another pairing request or replace a newer reply token.
fn admit_im_message(
    tx: &StoreTx<'_>, channel_id: &str, sender: &str, key: Option<&str>,
) -> Result<Option<ImAccessDecision>, StoreError> {
    if let Some(key) = key {
        let slot = format!("{IM_SEEN_MSGS_KV_PREFIX}{channel_id}");
        let mut seen = seen_im_messages(tx.get_kv(&slot)?)?;
        if seen.iter().any(|existing| existing == key) { return Ok(None); }
        seen.push(key.to_owned());
        seen.drain(..seen.len().saturating_sub(MAX_IM_SEEN_MSGS));
        tx.set_kv(&slot, &json!(seen))?;
    }
    sender_access(tx, channel_id, sender).map(Some)
}

fn telegram_offset(value: Option<Value>) -> Result<i64, StoreError> {
    Ok(value.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

fn im_session_conflict_text(locale: &str) -> &'static str {
    im_t(locale, [
        "This conversation was just updated elsewhere. Please send your message again.",
        "该对话刚刚在另一处更新，请重新发送你的消息。",
        "該對話剛剛在另一處更新，請重新傳送你的訊息。",
        "この会話は別の場所で更新されたばかりです。もう一度メッセージを送信してください。",
        "이 대화가 방금 다른 곳에서 업데이트되었습니다. 메시지를 다시 보내주세요.",
        "Dieser Chat wurde gerade an anderer Stelle aktualisiert. Bitte sende deine Nachricht erneut.",
        "Esta conversación se acaba de actualizar en otro lugar. Por favor, vuelve a enviar tu mensaje.",
        "Cette conversation vient d'être mise à jour ailleurs. Veuillez renvoyer votre message.",
        "Этот чат только что обновился в другом месте. Пожалуйста, отправьте сообщение ещё раз.",
        "Esta conversa acabou de ser atualizada em outro lugar. Envie sua mensagem novamente.",
        "تم تحديث هذه المحادثة للتو في مكان آخر. يرجى إرسال رسالتك مجدداً.",
        "Questa conversazione è stata appena aggiornata altrove. Invia di nuovo il tuo messaggio.",
        "यह बातचीत अभी किसी अन्य स्थान पर अपडेट हुई है। कृपया अपना संदेश फिर से भेजें।",
        "Percakapan ini baru saja diperbarui di tempat lain. Silakan kirim ulang pesan Anda.",
    ])
}

fn im_turn_failed_text(locale: &str) -> &'static str {
    im_t(locale, [
        "I couldn't finish this reply. Check the model and connection settings in Nola, then try again.",
        "这次回复未完成。请在 Nola 中检查模型和连接设置后重试。",
        "這次回覆未完成。請在 Nola 中檢查模型和連線設定後重試。",
        "回答を完了できませんでした。Nola のモデルと接続設定を確認して、もう一度お試しください。",
        "답변을 완료하지 못했습니다. Nola에서 모델과 연결 설정을 확인한 후 다시 시도하세요.",
        "Die Antwort konnte nicht abgeschlossen werden. Prüfe die Modell- und Verbindungseinstellungen in Nola und versuche es erneut.",
        "No se pudo completar la respuesta. Revisa la configuración del modelo y de la conexión en Nola y vuelve a intentarlo.",
        "La réponse est incomplète. Vérifiez les paramètres du modèle et de connexion dans Nola, puis réessayez.",
        "Не удалось завершить ответ. Проверьте настройки модели и подключения в Nola и повторите попытку.",
        "Não foi possível concluir a resposta. Confira as configurações do modelo e da conexão no Nola e tente novamente.",
        "تعذّر إكمال الرد. تحقّق من إعدادات النموذج والاتصال في Nola ثم أعد المحاولة.",
        "Non è stato possibile completare la risposta. Controlla le impostazioni del modello e della connessione in Nola e riprova.",
        "जवाब पूरा नहीं हो सका। Nola में मॉडल और कनेक्शन की सेटिंग जाँचें और फिर से कोशिश करें।",
        "Jawaban tidak dapat diselesaikan. Periksa pengaturan model dan koneksi di Nola, lalu coba lagi.",
    ])
}

impl ImTurnOutput {
    // A provider error may include request data or credentials. Only send
    // messages from the local catalog to a remote chat.
    fn for_delivery(store: &Store, channel: &MessagingChannel, thread: &str, result: Result<Self, String>) -> Self {
        result.unwrap_or_else(|err| {
            let binding = load_im_thread_binding(store, &channel.id, thread);
            let locale = resolve_im_locale(binding.as_ref(), &channel.kind);
            let text = if err.contains("concurrent session update conflict") || err.contains("advanced past expected revision") {
                im_session_conflict_text(locale)
            } else {
                im_turn_failed_text(locale)
            };
            Self { text: text.into(), ..Self::default() }
        })
    }

    fn send_media(&self, mut send: impl FnMut(&ImOutboundImage) -> Result<(), String>) -> Result<(), String> {
        // Try every attachment even if an earlier upload failed.
        let mut failed = false;
        for file in self.outbound_images.iter().chain(&self.outbound_videos) {
            failed |= send(file).is_err();
        }
        if failed { Err("media delivery failed".into()) } else { Ok(()) }
    }
}

fn im_image_download_failed_text(locale: &str) -> &'static str {
    im_t(locale, ["Could not download or decode the image (invalid format, too large, or download failed). Please send it again.", "未能下载或解析这张图片（文件无效、过大或下载失败），请重新发送。", "未能下載或解析這張圖片（檔案無效、過大或下載失敗），請重新傳送。", "画像をダウンロードまたは解析できませんでした（無効な形式・サイズ超過・取得失敗）。もう一度送信してください。", "이미지를 다운로드하거나 해석하지 못했습니다(형식 오류, 크기 초과 또는 다운로드 실패). 다시 보내주세요.", "Das Bild konnte nicht heruntergeladen oder verarbeitet werden (ungültiges Format, zu groß oder Download fehlgeschlagen). Bitte erneut senden.", "No se pudo descargar o procesar la imagen (formato no válido, demasiado grande o error de descarga). Por favor, envíala de nuevo.", "Impossible de télécharger ou d'analyser cette image (format invalide, fichier trop volumineux ou échec du téléchargement). Veuillez la renvoyer.", "Не удалось загрузить или распознать изображение (неверный формат, слишком большой размер или ошибка загрузки). Пожалуйста, отправьте его снова.", "Não foi possível baixar ou decodificar a imagem (formato inválido, muito grande ou falha no download). Envie novamente.", "تعذر تنزيل الصورة أو فك ترميزها (تنسيق غير صالح، أو حجم كبير جداً، أو فشل التنزيل). يرجى إرسالها مجدداً.", "Impossibile scaricare o decodificare l'immagine (formato non valido, troppo grande o download non riuscito). Inviala di nuovo.", "छवि डाउनलोड या डिकोड नहीं हो सकी (अमान्य फ़ॉर्मेट, बहुत बड़ी, या डाउनलोड विफल)। कृपया इसे फिर से भेजें।", "Tidak dapat mengunduh atau mendekode gambar (format tidak valid, terlalu besar, atau unduhan gagal). Silakan kirim lagi."])
}

pub fn build_image_media_attachment(bytes: &[u8], filename: &str) -> Option<MediaAttachment> {
    if bytes.is_empty() || bytes.len() > MAX_INBOUND_IMAGE_BYTES {
        return None;
    }
    let mime_type = nola_types::media::image_mime(bytes)?.to_string();
    let sha256 = hex::encode(Sha256::digest(bytes));
    Some(MediaAttachment {
        mime_type,
        filename: filename.to_string(),
        bytes_base64: BASE64.encode(bytes),
        sha256,
        raw_bytes_len: bytes.len(),
        document: None,
    })
}

fn extract_markdown_image_targets(markdown: &str) -> Vec<String> {
    markdown.match_indices("![").filter_map(|(at, _)| crate::messaging_format::link(&markdown[at + 1..]))
        .map(|(_, address, _)| address.to_owned()).filter(|address| !address.is_empty()).collect()
}

/// The pictures and videos a turn made, each once and within the limits of one reply.
struct OutboundMedia {
    allowed_roots: Vec<PathBuf>,
    seen: std::collections::HashSet<PathBuf>,
    images: Vec<ImOutboundImage>,
    videos: Vec<ImOutboundVideo>,
}

impl OutboundMedia {
    fn add(&mut self, candidate: &Path) -> Option<()> {
        let path = std::fs::canonicalize(candidate).ok()?;
        if !self.allowed_roots.iter().any(|root| path.starts_with(root)) || !self.seen.insert(path.clone()) { return None; }
        let (meta, mut file) = nola_tools::file_pipeline::open_regular_file_bounded(&path, MAX_OUTBOUND_VIDEO_BYTES as u64).ok()?;
        let mut head = Vec::new();
        Read::by_ref(&mut file).take(64).read_to_end(&mut head).ok()?;
        let image = nola_types::media::image_mime(&head);
        let mime_type = image.or_else(|| nola_types::media::video_mime(&head))?;
        let (list, most, largest) = if image.is_some() {
            (&mut self.images, MAX_OUTBOUND_IMAGES_PER_TURN, MAX_INBOUND_IMAGE_BYTES)
        } else {
            (&mut self.videos, MAX_OUTBOUND_VIDEOS_PER_TURN, MAX_OUTBOUND_VIDEO_BYTES)
        };
        if list.len() >= most || meta.len() > largest as u64 { return None; }
        let mut bytes = head;
        if bytes.len() as u64 > meta.len() { return None; }
        file.take(meta.len() + 1 - bytes.len() as u64).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len() { return None; }
        list.push(ImOutboundImage {
            filename: path.file_name()?.to_string_lossy().into_owned(),
            mime_type: mime_type.into(),
            bytes_len: bytes.len(),
            sha256: hex::encode(Sha256::digest(&bytes)),
            uri: Url::from_file_path(&path).map_or_else(|_| format!("file://{}", path.display()), |url| url.to_string()),
            path,
        });
        Some(())
    }
}

fn collect_outbound_media(
    effective_workspace: &Path,
    user_home: Option<&Path>,
    effects: &[ResourceEffect],
    tool_media: &[MediaAttachment],
    final_text: &str,
) -> (Vec<ImOutboundImage>, Vec<ImOutboundVideo>) {
    let allowed_roots: Vec<PathBuf> = [Some(effective_workspace.to_path_buf()), user_home.map(|home| home.join(".nola/artifacts"))]
        .into_iter().flatten().filter_map(|dir| std::fs::canonicalize(dir).ok()).collect();
    if allowed_roots.is_empty() { return (Vec::new(), Vec::new()); }

    let mut out = OutboundMedia { allowed_roots, seen: Default::default(), images: Vec::new(), videos: Vec::new() };
    // The files the turn wrote, then those its text shows.
    let written = effects.iter()
        .filter(|effect| matches!(effect.operation, ResourceOperation::Create | ResourceOperation::Edit))
        .map(|effect| effect.uri.clone());
    let shown = extract_markdown_image_targets(final_text).into_iter()
        .filter(|target| !["http://", "https://", "data:"].iter().any(|scheme| target.to_ascii_lowercase().starts_with(scheme)));
    for target in written.chain(shown) {
        let path = if target.to_ascii_lowercase().starts_with("file://") {
            Url::parse(&target).ok().and_then(|url| url.to_file_path().ok())
        } else {
            Some(effective_workspace.join(&target))
        };
        if let Some(path) = path { out.add(&path); }
    }
    // Materialize screenshots privately and atomically, with names derived
    // from their actual bytes. Never follow an artifact directory outside the workspace.
    if out.images.len() < MAX_OUTBOUND_IMAGES_PER_TURN && !tool_media.is_empty() {
        let dir = effective_workspace.join(".nola/artifacts/screenshots");
        let within = || nola_tools::file_pipeline::path_within_workspace(effective_workspace, &dir);
        if within() && std::fs::create_dir_all(&dir).is_ok() && within() {
            for att in tool_media {
                if out.images.len() >= MAX_OUTBOUND_IMAGES_PER_TURN { break; }
                let raw = att.bytes_base64.trim();
                if !att.mime_type.starts_with("image/") || raw.len() > MAX_INBOUND_IMAGE_BYTES.div_ceil(3) * 4 { continue; }
                let Ok(bytes) = BASE64.decode(raw) else { continue };
                if bytes.len() > MAX_INBOUND_IMAGE_BYTES { continue; }
                let Some(mime) = nola_types::media::image_mime(&bytes) else { continue };
                let sha256 = hex::encode(Sha256::digest(&bytes));
                if out.images.iter().any(|item| item.sha256 == sha256) { continue; }
                let ext = nola_types::media::extension(mime).unwrap_or("png");
                let target = dir.join(format!("shot-{sha256}.{ext}"));
                if nola_store::atomic_write_restricted(&target, &bytes).is_err() { continue; }
                let Ok(path) = std::fs::canonicalize(&target) else { continue };
                if !within() || !out.seen.insert(path.clone()) { continue; }
                out.images.push(ImOutboundImage {
                    uri: Url::from_file_path(&path).map_or_else(|_| format!("file://{}", path.display()), |url| url.to_string()),
                    path, mime_type: mime.to_owned(), bytes_len: bytes.len(), sha256,
                    filename: if att.filename.trim().is_empty() { format!("screenshot.{ext}") } else { att.filename.clone() },
                });
            }
        }
    }
    (out.images, out.videos)
}

/// Shared AgentEngine turn executor for native IM gateways with streaming callback support.
pub fn run_im_agent_turn<F: FnMut(&str)>(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    on_delta: F,
) -> Result<String, String> {
    run_im_agent_turn_with_media(store, caller, route, workspace_root, channel, thread_id, sender_id, text, Vec::new(), on_delta)
}

/// Shared AgentEngine turn executor supporting multimodal image attachments (`MediaAttachment`).
pub fn run_im_agent_turn_with_media<F: FnMut(&str)>(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    media: Vec<MediaAttachment>,
    on_delta: F,
) -> Result<String, String> {
    run_im_agent_turn_detailed(store, caller, route, workspace_root, channel, thread_id, sender_id, text, media, on_delta).map(|o| o.text)
}

/// Shared AgentEngine turn executor returning both reply text and any outbound images.
pub fn run_im_agent_turn_detailed<F: FnMut(&str)>(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    media: Vec<MediaAttachment>,
    on_delta: F,
) -> Result<ImTurnOutput, String> {
    run_im_agent_turn_with_media_and_vault(store, None, caller, route, workspace_root, channel, thread_id, sender_id, text, media, None, on_delta)
}

pub(crate) fn im_language_system_hint(binding: Option<&ImThreadBinding>, channel_kind: &str) -> String {
    let im_locale = resolve_im_locale(binding, channel_kind);
    if binding.and_then(|b| b.locale.as_deref()).and_then(normalize_im_locale).is_some() {
        format!(
            " Preferred reply language: {} ({}). Reply in this language unless the user explicitly writes in another language.",
            im_locale_display_name(im_locale),
            im_locale
        )
    } else if im_locale == "zh-Hans" {
        " Default reply language for this channel is Simplified Chinese (zh-Hans). Reply in Chinese unless the user writes in another language.".to_string()
    } else {
        String::new()
    }
}

thread_local! {
    static CURRENT_IM_TURN_CANCEL: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

struct ImTurnCancelScope(Option<Arc<AtomicBool>>);

impl ImTurnCancelScope {
    fn enter(cancel: Arc<AtomicBool>) -> Self {
        let prev = CURRENT_IM_TURN_CANCEL.with(|slot| slot.borrow_mut().replace(cancel));
        Self(prev)
    }
}

impl Drop for ImTurnCancelScope {
    fn drop(&mut self) {
        let prev = self.0.take();
        CURRENT_IM_TURN_CANCEL.with(|slot| {
            *slot.borrow_mut() = prev;
        });
    }
}

fn current_im_turn_cancel() -> Arc<AtomicBool> {
    CURRENT_IM_TURN_CANCEL
        .with(|slot| slot.borrow().clone())
        .unwrap_or_else(|| Arc::new(AtomicBool::new(false)))
}

/// All native IM connections and webhooks execute the same bound turn. Only
/// delivery, attachment handling and streaming differ between transports.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_bound_im_turn(
    store: &Store, vault: Option<&Vault>, caller: Arc<dyn ModelCaller>, route: ModelRouteConfig,
    channel: &MessagingChannel, thread: &ImThreadContext, text: &str, media: Vec<MediaAttachment>,
    extra_tools: Option<&ExtraToolsHook>, stream: bool, on_event: impl FnMut(AgentEvent),
) -> Result<nola_engine::AgentRunResult, String> {
    let session_id = &thread.session_id;
    let binding = &thread.binding;
    let effective_workspace = nola_tools::canonicalize_clean(&thread.workspace)
        .ok().filter(|p| p.is_dir())
        .ok_or_else(|| im_directory_missing(resolve_im_locale(binding.as_ref(), &channel.kind), &thread.workspace))?;
    let (effective_route, _, _) = resolve_im_effective_model_route(
        store,
        vault,
        &route,
        binding.as_ref().and_then(|b| b.model_override.as_deref()),
    );
    let lang_hint = im_language_system_hint(binding.as_ref(), &channel.kind);

    let user_home = user_home_dir();
    let suite = Arc::new(crate::ModulesSuite::new(store.clone(), effective_workspace.clone(), user_home.clone()));
    let mut registry = suite.tool_registry();
    if let Some(hook) = extra_tools {
        hook(store, &mut registry);
    }
    let engine = AgentEngine::new(store.clone(), Arc::new(registry), caller);
    let policy = crate::tool_policy::unattended(store, &effective_workspace, user_home.as_deref());
    let mut ctx = ToolContext::new(&effective_workspace).with_session_id(session_id);
    ctx.permission_profile = policy.profile;
    ctx.network_allowed = policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();

    let hooks = crate::local_models_plugins::load_configured_hooks(store, &effective_workspace, user_home.as_deref(), policy.workspace_trusted);
    let turn_cancel = current_im_turn_cancel();
    let mut ctx = ctx;
    ctx.cancel = Some(Arc::clone(&turn_cancel));
    let run_cfg = AgentRunConfig {
        session_id: Some(session_id.clone()),
        resume: true,
        route: effective_route,
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "messaging_channel".into(),
            text: format!(
                "You are Nola, a concise local-first AI assistant replying via messaging channel '{}' ({}). Keep answers clear and well-structured for chat.{}",
                channel.name, channel.kind, lang_hint
            ),
        }],
        host_capabilities: HostCapabilities { interactive_user_input: false, network_allowed: policy.network_allowed },
        policy,
        hooks,
        approval: None,
        max_steps: 16,
        force_tool_set: ForceToolSet::Auto,
        stream,
        json_schema: None,
        cancel: turn_cancel,
        auto_recall_memory: crate::memory::brings_memories(store, Some(session_id)),
        inbox: None,
    };

    engine.run_with_media(&ctx, text, media, run_cfg, on_event).map_err(|e| e.to_string())
}

fn run_im_agent_turn_with_media_and_vault<F: FnMut(&str)>(
    store: &Store,
    vault: Option<&Vault>,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    media: Vec<MediaAttachment>,
    extra_tools: Option<&ExtraToolsHook>,
    mut on_delta: F,
) -> Result<ImTurnOutput, String> {
    if media.is_empty() {
        if let Some(cmd_reply) = try_handle_im_slash_command(store, channel, thread_id, workspace_root, &route, text) {
            return Ok(ImTurnOutput { text: cmd_reply, ..ImTurnOutput::default() });
        }
    }
    let effective_text = if text.trim().is_empty() && !media.is_empty() {
        "Please analyze the attached media."
    } else {
        text
    };

    let thread = im_thread_context(store, &channel.id, thread_id, workspace_root)?;
    let session_id = &thread.session_id;
    let effective_workspace = &thread.workspace;
    let inbound_attachments: Vec<ImChannelAttachment> = media
        .iter()
        .map(|m| ImChannelAttachment {
            filename: m.filename.clone(),
            mime_type: m.mime_type.clone(),
            size_bytes: m.raw_bytes_len,
            sha256: m.sha256.clone(),
            uri: String::new(),
        })
        .collect();
    let _ = store.append_event(
        &session_id,
        "messaging_inbound",
        json!({
            "channel_id": channel.id, "channel_kind": channel.kind, "chat_id": thread_id,
            "sender": sender_id, "text": effective_text, "media_count": media.len(),
            "attachments": inbound_attachments,
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );

    let mut accumulated = String::new();
    let res = run_bound_im_turn(
        store, vault, caller, route, channel, &thread, effective_text, media, extra_tools, true,
        |ev| match ev {
            AgentEvent::TextDelta { delta } => {
                accumulated.push_str(&delta);
                on_delta(&accumulated);
            }
            AgentEvent::StreamReset => { accumulated.clear(); on_delta(""); }
            _ => {}
        },
    )?;

    let final_text = if !res.final_text.trim().is_empty() {
        res.final_text
    } else if !accumulated.trim().is_empty() {
        accumulated
    } else {
        im_turn_failed_text(resolve_im_locale(thread.binding.as_ref(), &channel.kind)).to_string()
    };

    let (outbound_images, outbound_videos) = collect_outbound_media(
        effective_workspace,
        user_home_dir().as_deref(),
        &res.effects,
        &res.tool_media,
        &final_text,
    );
    let outbound_attachments: Vec<ImChannelAttachment> = outbound_images
        .iter()
        .chain(outbound_videos.iter())
        .map(|item| ImChannelAttachment {
            filename: item.filename.clone(),
            mime_type: item.mime_type.clone(),
            size_bytes: item.bytes_len,
            sha256: item.sha256.clone(),
            uri: item.uri.clone(),
        })
        .collect();
    let _ = store.append_event(
        &session_id,
        "messaging_outbound",
        json!({
            "channel_id": channel.id, "channel_kind": channel.kind, "chat_id": thread_id,
            "reply": final_text, "attachments": outbound_attachments,
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(ImTurnOutput { text: final_text, outbound_images, outbound_videos })
}

// ============================================================================
// 2. Telegram Long-Polling + Throttled Streaming Message Edit
// ============================================================================

fn telegram_api_url(api_base: &str, bot_token: &str, method: &str) -> String {
    format!("{}/bot{bot_token}/{method}", api_base.trim_end_matches('/'))
}

fn telegram_register_bot_commands(api_base: &str, bot_token: &str) {
    let Ok(client) = im_http_client(Duration::from_secs(10)) else { return };
    let commands: Vec<Value> = slash_commands(MESSAGES)
        .map(|command| json!({ "command": command.name.trim_start_matches('/'), "description": command.text[0] })).collect();
    let _ = client.post(telegram_api_url(api_base, bot_token, "setMyCommands")).json(&json!({ "commands": commands })).send();
}

/// Send or change a formatted message. Text that Telegram cannot read as formatted goes out as it is.
/// Any other refusal, such as "too many requests", is no reason to lose the format.
fn telegram_put_text(
    client: &reqwest::blocking::Client, api_base: &str, bot_token: &str, method: &str, target: Value, text: &str,
) -> Result<Value, String> {
    let put = |text: &str, html: bool| -> Result<Value, (u16, String)> {
        let mut body = target.clone();
        body["text"] = json!(text);
        if html { body["parse_mode"] = json!("HTML"); }
        let resp = client.post(telegram_api_url(api_base, bot_token, method)).json(&body).send()
            .map_err(|e| (0, format!("telegram {method} failed: {}", e.without_url())))?;
        let status = resp.status();
        let answer: Value = resp.json().unwrap_or_default();
        if status.is_success() && answer["ok"] == true { return Ok(answer); }
        let reason = answer["description"].as_str().unwrap_or_default();
        if method == "editMessageText" && status.as_u16() == 400 && reason.contains("message is not modified") { return Ok(answer); }
        Err((status.as_u16(), format!("telegram {method} HTTP {status}: {reason}")))
    };
    match put(&crate::messaging_format::markdown_to_telegram_html(text), true) {
        Err((400, reason)) if reason.contains("can't parse") || reason.contains("too long") => put(text, false).map_err(|(_, reason)| reason),
        answer => answer.map_err(|(_, reason)| reason),
    }
}

fn telegram_send_message(
    client: &reqwest::blocking::Client,
    api_base: &str,
    bot_token: &str,
    chat_id: &str,
    text: &str,
) -> Result<Option<i64>, String> {
    let answer = telegram_put_text(client, api_base, bot_token, "sendMessage", json!({ "chat_id": chat_id }), text)?;
    Ok(answer.pointer("/result/message_id").and_then(Value::as_i64))
}

fn telegram_edit_message(
    client: &reqwest::blocking::Client,
    api_base: &str,
    bot_token: &str,
    chat_id: &str,
    message_id: i64,
    text: &str,
) -> Result<(), String> {
    telegram_put_text(client, api_base, bot_token, "editMessageText", json!({ "chat_id": chat_id, "message_id": message_id }), text).map(drop)
}

fn telegram_send_media(
    client: &reqwest::blocking::Client, api_base: &str, bot_token: &str, chat_id: &str, media: &ImOutboundImage,
) -> Result<(), String> {
    let bytes = media.verified_bytes()?;
    let mut fields = vec![("chat_id", chat_id)];
    let (method, field) = if media.mime_type.starts_with("video/") {
        fields.push(("supports_streaming", "true"));
        ("sendVideo", "video")
    } else { ("sendPhoto", "photo") };
    let (kind, body) = build_multipart_form_data(&fields, field, &media.filename, &media.mime_type, &bytes);
    let resp = client.post(telegram_api_url(api_base, bot_token, method))
        .header("Content-Type", kind).body(body).send().map_err(|e| e.without_url().to_string())?;
    let status = resp.status();
    if !status.is_success() || resp.json::<Value>().ok().and_then(|v| v["ok"].as_bool()) != Some(true) {
        return Err(format!("telegram {method} HTTP {status}"));
    }
    Ok(())
}

fn telegram_download_media(
    client: &reqwest::blocking::Client, api_base: &str, bot_token: &str, file_id: &str, video: bool,
) -> Option<MediaAttachment> {
    let info_url = format!("{}?file_id={}", telegram_api_url(api_base, bot_token, "getFile"), url_encode(file_id));
    let info: Value = client.get(&info_url).send().ok()?.error_for_status().ok()?.json().ok()?;
    let path = info.pointer("/result/file_path")?.as_str()?;
    if !is_safe_telegram_file_path(path) { return None; }
    let file_url = format!("{}/file/bot{bot_token}/{path}", api_base.trim_end_matches('/'));
    let mut resp = client.get(&file_url).send().ok()?;
    let limit = if video { MAX_INBOUND_VIDEO_BYTES } else { MAX_INBOUND_IMAGE_BYTES };
    let bytes = read_bounded_bytes(&mut resp, limit)?;
    let name = path.rsplit('/').next()?;
    if video { build_video_media_attachment(&bytes, name) } else { build_image_media_attachment(&bytes, name) }
}

/// Run a single Telegram `getUpdates` long-poll cycle for one channel.
/// Returns the number of processed updates.
pub fn poll_telegram_long_once(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    bot_token: &str,
    long_poll_timeout_secs: u64,
) -> Result<usize, String> {
    poll_telegram_long_once_with_vault(store, None, caller, route, workspace_root, channel, bot_token, long_poll_timeout_secs, None)
}

fn poll_telegram_long_once_with_vault(
    store: &Store,
    vault: Option<&Vault>,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    bot_token: &str,
    long_poll_timeout_secs: u64,
    extra_tools: Option<&ExtraToolsHook>,
) -> Result<usize, String> {
    let cfg = load_im_channel_config(store, &channel.id);
    let api_base = cfg.telegram_api_base.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_TELEGRAM_API_BASE);
    let offset_key = format!("telegram_offset:{}", channel.id);
    let next_offset = store.get_kv(&offset_key).and_then(telegram_offset).map_err(|e| e.to_string())?;
    let client = im_http_client(Duration::from_secs(long_poll_timeout_secs + 10))?;

    let poll_url = format!("{}?offset={next_offset}&timeout={long_poll_timeout_secs}&limit=10", telegram_api_url(api_base, bot_token, "getUpdates"));
    let resp = client.get(&poll_url).send().map_err(|e| format!("telegram getUpdates failed: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("telegram getUpdates HTTP {}", resp.status()));
    }
    let body: Value = resp.json().map_err(|e| e.without_url().to_string())?;
    if body["ok"] != true { return Err("telegram getUpdates refused".into()); }
    let updates = body["result"].as_array().ok_or("invalid telegram getUpdates result")?;

    let mut processed = 0usize;
    for upd in updates {
        let Some(uid) = upd.get("update_id").and_then(Value::as_i64) else { continue };
        let text = first_str(&upd, &["/message/text", "/message/caption", "/text"]).unwrap_or("");
        let photo_file_id = upd
            .pointer("/message/photo")
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|p| p.get("file_id"))
            .and_then(Value::as_str)
            .or_else(|| {
                upd.pointer("/message/document/mime_type")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("image/"))
                    .then(|| upd.pointer("/message/document/file_id").and_then(Value::as_str))
                    .flatten()
            });
        let video_file_id = upd
            .pointer("/message/video/file_id")
            .or_else(|| upd.pointer("/message/animation/file_id"))
            .or_else(|| upd.pointer("/message/video_note/file_id"))
            .and_then(Value::as_str)
            .or_else(|| {
                upd.pointer("/message/document/mime_type")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("video/"))
                    .then(|| upd.pointer("/message/document/file_id").and_then(Value::as_str))
                    .flatten()
            });
        let chat_id = val_id_str(upd.pointer("/message/chat/id").or_else(|| upd.pointer("/chat_id"))).unwrap_or_default();
        let sender_id = val_id_str(upd.pointer("/message/from/id"))
            .or_else(|| upd.pointer("/message/from/username").and_then(Value::as_str).map(ToString::to_string))
            .unwrap_or_else(|| chat_id.clone());

        let actionable = !chat_id.is_empty() && (!text.is_empty() || photo_file_id.is_some() || video_file_id.is_some());
        // Advance past ignored updates too, but never past a failed access check.
        let Some(access) = store.with_write_tx(|tx| {
            if uid < telegram_offset(tx.get_kv(&offset_key)?)? { return Ok(None); }
            let access = actionable.then(|| sender_access(tx, &channel.id, &sender_id)).transpose()?;
            tx.set_kv(&offset_key, &json!(uid.saturating_add(1)))?;
            Ok(access)
        }).map_err(|e| e.to_string())? else { continue };
        if let ImAccessDecision::PairingRequired { code } = access {
            let notice = pairing_notice_text_for_channel(&channel.kind, &channel.id, &sender_id, &code);
            telegram_send_message(&client, api_base, bot_token, &chat_id, &notice)?;
            processed += 1;
            continue;
        }

        let media: Vec<_> = [(photo_file_id, false), (video_file_id, true)].into_iter()
            .filter_map(|(id, video)| telegram_download_media(&client, api_base, bot_token, id?, video)).collect();
        if (photo_file_id.is_some() || video_file_id.is_some()) && media.is_empty() && text.is_empty() {
            telegram_send_message(&client, api_base, bot_token, &chat_id, image_download_failed_notice(store, channel, &chat_id))?;
            processed += 1;
            continue;
        }

        let placeholder_id = telegram_send_message(&client, api_base, bot_token, &chat_id, "⏳ ...").ok().flatten();
        let mut last_edit = Instant::now();
        let mut last_sent_text = String::new();
        let reply_res = run_im_agent_turn_with_media_and_vault(
            store, vault, Arc::clone(&caller), route.clone(), workspace_root, channel, &chat_id, &sender_id, text, media, extra_tools,
            |acc| {
                if let Some(mid) = placeholder_id {
                    if acc.trim().is_empty() || last_edit.elapsed() < Duration::from_millis(STREAM_EDIT_INTERVAL_MS) { return; }
                    let preview: String = acc.chars().take(3800).collect();
                    if preview == last_sent_text { return; }
                    if telegram_edit_message(&client, api_base, bot_token, &chat_id, mid, &preview).is_ok() { last_sent_text = preview; }
                    // Also after a refusal: Telegram counts every try.
                    last_edit = Instant::now();
                }
            },
        );
        let reply = ImTurnOutput::for_delivery(store, channel, &chat_id, reply_res);
        for (idx, chunk) in crate::messaging_format::split_markdown_chunks(&reply.text, 3800).iter().enumerate() {
            if let Some(mid) = placeholder_id.filter(|_| idx == 0) {
                if *chunk == last_sent_text || telegram_edit_message(&client, api_base, bot_token, &chat_id, mid, chunk).is_ok() {
                    continue;
                }
            }
            telegram_send_message(&client, api_base, bot_token, &chat_id, chunk)?;
        }
        reply.send_media(|file| telegram_send_media(&client, api_base, bot_token, &chat_id, file))?;
        processed += 1;
    }

    Ok(processed)
}

// ============================================================================
// 3. Minimal Synchronous RFC 6455 WebSocket Client (ws:// and wss://)
// ============================================================================

enum WsTransport {
    Plain(TcpStream),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    NativeTls(Box<native_tls::TlsStream<TcpStream>>),
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Rustls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl WsTransport {
    fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_read_timeout(dur),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::NativeTls(s) => s.get_ref().set_read_timeout(dur),
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::Rustls(s) => s.get_ref().set_read_timeout(dur),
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

pub enum WsMessage {
    Binary(Vec<u8>),
    Text(String),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

struct SyncWsClient {
    stream: WsTransport,
}

impl SyncWsClient {
    fn connect(ws_url: &str) -> Result<Self, String> {
        let parsed = Url::parse(ws_url).map_err(|e| format!("invalid ws url: {e}"))?;
        let use_tls = match parsed.scheme() {
            "wss" => true,
            "ws" => false,
            other => return Err(format!("unsupported ws scheme '{other}'")),
        };
        let host = parsed.host_str().ok_or("ws url missing host")?;
        let port = parsed.port().unwrap_or(if use_tls { 443 } else { 80 });
        let addr = format!("{host}:{port}")
            .to_socket_addrs()
            .map_err(|e| format!("dns resolve failed: {e}"))?
            .next()
            .ok_or("no socket address resolved")?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
            .map_err(|e| format!("tcp connect failed: {e}"))?;
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));

        let mut stream = if use_tls {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                let connector = native_tls::TlsConnector::new().map_err(|e| format!("tls init failed: {e}"))?;
                WsTransport::NativeTls(Box::new(connector.connect(host, tcp).map_err(|e| format!("tls handshake failed: {e}"))?))
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let mut root_store = rustls::RootCertStore::empty();
                root_store.add_trust_anchors(webpki_roots::TLS_SERVER_ROOTS.iter().map(|ta| {
                    rustls::OwnedTrustAnchor::from_subject_spki_name_constraints(ta.subject, ta.spki, ta.name_constraints)
                }));
                let cfg = rustls::ClientConfig::builder()
                    .with_safe_defaults()
                    .with_root_certificates(root_store)
                    .with_no_client_auth();
                let server_name = rustls::ServerName::try_from(host).map_err(|_| format!("invalid tls server name '{host}'"))?;
                let conn = rustls::ClientConnection::new(Arc::new(cfg), server_name).map_err(|e| format!("rustls init failed: {e}"))?;
                WsTransport::Rustls(Box::new(rustls::StreamOwned::new(conn, tcp)))
            }
        } else {
            WsTransport::Plain(tcp)
        };

        let mut key_bytes = [0u8; 16];
        let _ = SystemRandom::new().fill(&mut key_bytes);
        let ws_key = BASE64.encode(key_bytes);

        let mut path_q = if parsed.path().is_empty() { "/".to_string() } else { parsed.path().to_string() };
        if let Some(q) = parsed.query() {
            path_q.push('?');
            path_q.push_str(q);
        }
        let host_hdr = if (use_tls && port == 443) || (!use_tls && port == 80) { host.to_string() } else { format!("{host}:{port}") };
        let req = format!(
            "GET {path_q} HTTP/1.1\r\nHost: {host_hdr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).and_then(|_| stream.flush()).map_err(|e| format!("ws handshake write failed: {e}"))?;

        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            if header_buf.len() > 16_384 {
                return Err("ws handshake response header too large".into());
            }
            stream.read_exact(&mut byte).map_err(|e| format!("ws handshake read failed: {e}"))?;
            header_buf.push(byte[0]);
        }
        let header_str = String::from_utf8_lossy(&header_buf);
        let status_line = header_str.lines().next().unwrap_or("");
        if !status_line.contains("101") {
            return Err(format!("ws upgrade rejected: {status_line}"));
        }
        let expected_accept = BASE64.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        if !header_str.lines().any(|line| {
            line.split_once(':').is_some_and(|(k, v)| k.eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept)
        }) {
            return Err("ws Sec-WebSocket-Accept mismatch".into());
        }
        Ok(Self { stream })
    }

    fn set_read_timeout(&self, dur: Option<Duration>) {
        let _ = self.stream.set_read_timeout(dur);
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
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
        self.stream.write_all(&frame).and_then(|_| self.stream.flush()).map_err(|e| format!("ws send failed: {e}"))
    }

    fn send_binary(&mut self, data: &[u8]) -> Result<(), String> { self.send_frame(0x2, data) }
    fn send_pong(&mut self, data: &[u8]) -> Result<(), String> { self.send_frame(0xA, data) }

    /// Returns `Ok(None)` on read timeout (so the caller can check shutdown / send ping).
    fn read_message(&mut self) -> Result<Option<WsMessage>, String> {
        let mut assembled = Vec::new();
        let mut first_opcode: Option<u8> = None;

        loop {
            let mut hdr = [0u8; 2];
            match self.stream.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) && first_opcode.is_none() => {
                    return Ok(None);
                }
                Err(e) => return Err(format!("ws read header failed: {e}")),
            }
            let (fin, opcode, masked) = ((hdr[0] & 0x80) != 0, hdr[0] & 0x0F, (hdr[1] & 0x80) != 0);
            let len = match (hdr[1] & 0x7F) as u64 {
                126 => {
                    let mut ext = [0u8; 2];
                    self.stream.read_exact(&mut ext).map_err(|e| format!("ws read len16 failed: {e}"))?;
                    u16::from_be_bytes(ext) as u64
                }
                127 => {
                    let mut ext = [0u8; 8];
                    self.stream.read_exact(&mut ext).map_err(|e| format!("ws read len64 failed: {e}"))?;
                    u64::from_be_bytes(ext)
                }
                n => n,
            };
            if len > MAX_WS_MESSAGE_BYTES as u64 {
                return Err(format!("ws frame too large: {len} bytes"));
            }
            let mut mask = [0u8; 4];
            if masked {
                self.stream.read_exact(&mut mask).map_err(|e| format!("ws read mask failed: {e}"))?;
            }
            let mut payload = vec![0u8; len as usize];
            if len > 0 {
                self.stream.read_exact(&mut payload).map_err(|e| format!("ws read payload failed: {e}"))?;
                if masked {
                    for (i, b) in payload.iter_mut().enumerate() { *b ^= mask[i % 4]; }
                }
            }
            match opcode {
                0x8 => return Ok(Some(WsMessage::Close)),
                0x9 => return Ok(Some(WsMessage::Ping(payload))),
                0xA => return Ok(Some(WsMessage::Pong(payload))),
                0x0 | 0x1 | 0x2 => {
                    if assembled.len().saturating_add(payload.len()) > MAX_WS_MESSAGE_BYTES {
                        return Err(format!("ws assembled message too large: {} bytes", assembled.len().saturating_add(payload.len())));
                    }
                    if opcode != 0x0 {
                        first_opcode = Some(opcode);
                    }
                    assembled.extend_from_slice(&payload);
                    if fin { break; }
                }
                _ => if fin { return Ok(None); },
            }
        }
        Ok(Some(match first_opcode {
            Some(0x1) => WsMessage::Text(String::from_utf8_lossy(&assembled).into_owned()),
            _ => WsMessage::Binary(assembled),
        }))
    }
}

// ============================================================================
// 4. Feishu / Lark Official WebSocket (`pbbp2.Frame`) + CardKit v1 Streaming
// ============================================================================

const FEISHU_FRAME_CONTROL: i32 = 0;
const FEISHU_FRAME_DATA: i32 = 1;

#[derive(Debug, Clone, Default)]
pub struct FeishuPbFrame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    pub method: i32,
    pub headers: Vec<(String, String)>,
    pub payload_encoding: Option<String>,
    pub payload_type: Option<String>,
    pub payload: Option<Vec<u8>>,
    pub log_id_new: Option<String>,
}

impl FeishuPbFrame {
    pub fn header(&self, key: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.seq_id != 0 { pb_write_varint_field(&mut out, 1, self.seq_id); }
        if self.log_id != 0 { pb_write_varint_field(&mut out, 2, self.log_id); }
        if self.service != 0 { pb_write_varint_field(&mut out, 3, self.service as i64 as u64); }
        if self.method != 0 { pb_write_varint_field(&mut out, 4, self.method as i64 as u64); }
        for (k, v) in &self.headers {
            let mut hbuf = Vec::new();
            if !k.is_empty() { pb_write_bytes_field(&mut hbuf, 1, k.as_bytes()); }
            if !v.is_empty() { pb_write_bytes_field(&mut hbuf, 2, v.as_bytes()); }
            pb_write_bytes_field(&mut out, 5, &hbuf);
        }
        if let Some(ref enc) = self.payload_encoding { pb_write_bytes_field(&mut out, 6, enc.as_bytes()); }
        if let Some(ref pt) = self.payload_type { pb_write_bytes_field(&mut out, 7, pt.as_bytes()); }
        if let Some(ref payload) = self.payload { pb_write_bytes_field(&mut out, 8, payload); }
        if let Some(ref lid) = self.log_id_new { pb_write_bytes_field(&mut out, 9, lid.as_bytes()); }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, String> {
        let mut frame = Self::default();
        let mut pos = 0usize;
        while pos < data.len() {
            let tag = pb_read_varint(data, &mut pos)?;
            match (tag >> 3, tag & 0x07) {
                (1, 0) => frame.seq_id = pb_read_varint(data, &mut pos)?,
                (2, 0) => frame.log_id = pb_read_varint(data, &mut pos)?,
                (3, 0) => frame.service = pb_read_varint(data, &mut pos)? as i32,
                (4, 0) => frame.method = pb_read_varint(data, &mut pos)? as i32,
                (5, 2) => {
                    let hbytes = pb_read_bytes(data, &mut pos)?;
                    let (mut hpos, mut k, mut v) = (0usize, String::new(), String::new());
                    while hpos < hbytes.len() {
                        let htag = pb_read_varint(hbytes, &mut hpos)?;
                        match (htag >> 3, htag & 0x07) {
                            (1, 2) => k = String::from_utf8_lossy(pb_read_bytes(hbytes, &mut hpos)?).into_owned(),
                            (2, 2) => v = String::from_utf8_lossy(pb_read_bytes(hbytes, &mut hpos)?).into_owned(),
                            (_, w) => pb_skip_field(hbytes, &mut hpos, w)?,
                        }
                    }
                    frame.headers.push((k, v));
                }
                (6, 2) => frame.payload_encoding = Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned()),
                (7, 2) => frame.payload_type = Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned()),
                (8, 2) => frame.payload = Some(pb_read_bytes(data, &mut pos)?.to_vec()),
                (9, 2) => frame.log_id_new = Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned()),
                (_, w) => pb_skip_field(data, &mut pos, w)?,
            }
        }
        Ok(frame)
    }
}

fn pb_write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 { b |= 0x80; }
        out.push(b);
        if v == 0 { break; }
    }
}

fn pb_write_varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    pb_write_varint(out, (field as u64) << 3);
    pb_write_varint(out, v);
}

fn pb_write_bytes_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    pb_write_varint(out, ((field as u64) << 3) | 2);
    pb_write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn pb_read_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let (mut result, mut shift) = (0u64, 0u32);
    while *pos < data.len() {
        let b = data[*pos];
        *pos += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 { return Ok(result); }
        shift += 7;
        if shift >= 64 { return Err("protobuf varint overflow".into()); }
    }
    Err("unexpected EOF reading protobuf varint".into())
}

fn pb_read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
    let len = pb_read_varint(data, pos)? as usize;
    if *pos + len > data.len() {
        return Err("unexpected EOF reading protobuf bytes".into());
    }
    let slice = &data[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn pb_skip_field(data: &[u8], pos: &mut usize, wire: u64) -> Result<(), String> {
    match wire {
        0 => { pb_read_varint(data, pos)?; Ok(()) }
        1 => if *pos + 8 > data.len() { Err("protobuf EOF skipping fixed64".into()) } else { *pos += 8; Ok(()) },
        2 => { pb_read_bytes(data, pos)?; Ok(()) }
        5 => if *pos + 4 > data.len() { Err("protobuf EOF skipping fixed32".into()) } else { *pos += 4; Ok(()) },
        _ => Err(format!("unsupported protobuf wire type {wire}")),
    }
}

fn feishu_tenant_token_cache() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn feishu_request(request: reqwest::blocking::RequestBuilder) -> Result<Value, String> {
    let mut response = request.send().map_err(|e| e.without_url().to_string())?;
    let bytes = read_bounded_bytes(&mut response, 256 * 1024)
        .ok_or_else(|| format!("invalid Feishu response (HTTP {})", response.status()))?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid Feishu response")?;
    match body["code"].as_i64() {
        Some(0) => Ok(body),
        Some(code) => Err(format!("Feishu request refused ({code})")),
        None => Err("Feishu response missing code".into()),
    }
}

fn feishu_fetch_tenant_token_with_expiry(
    client: &reqwest::blocking::Client,
    domain: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, u64), String> {
    let url = format!("{}/open-apis/auth/v3/tenant_access_token/internal", domain.trim_end_matches('/'));
    let body = feishu_request(client.post(url).json(&json!({ "app_id": app_id, "app_secret": app_secret })))?;
    let token = body["tenant_access_token"].as_str().filter(|s| !s.is_empty()).ok_or("feishu response missing tenant_access_token")?;
    Ok((token.to_owned(), body["expire"].as_u64().unwrap_or(7200)))
}

fn feishu_get_cached_tenant_token(
    client: &reqwest::blocking::Client,
    channel_id: &str,
    domain: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<String, String> {
    let cache_key = format!("{channel_id}:{domain}:{app_id}");
    if let Ok(guard) = feishu_tenant_token_cache().lock() {
        if let Some((token, expires_at)) = guard.get(&cache_key) {
            if Instant::now() < *expires_at {
                return Ok(token.clone());
            }
        }
    }
    let (token, expire_secs) = feishu_fetch_tenant_token_with_expiry(client, domain, app_id, app_secret)?;
    let ttl = Duration::from_secs(expire_secs.saturating_sub(120).max(30));
    if let Ok(mut guard) = feishu_tenant_token_cache().lock() {
        guard.insert(cache_key, (token.clone(), Instant::now() + ttl));
    }
    Ok(token)
}

fn feishu_send_im_message(
    client: &reqwest::blocking::Client,
    domain: &str,
    tenant_token: &str,
    chat_id: &str,
    msg_type: &str,
    content: Value,
) -> Result<(), String> {
    let url = format!("{}/open-apis/im/v1/messages?receive_id_type=chat_id", domain.trim_end_matches('/'));
    feishu_request(client.post(url).bearer_auth(tenant_token).json(&json!({
        "receive_id": chat_id, "msg_type": msg_type, "content": content.to_string()
    }))).map(drop)
}

fn feishu_send_text_message(
    client: &reqwest::blocking::Client,
    domain: &str,
    tenant_token: &str,
    chat_id: &str,
    text: &str,
) -> Result<(), String> {
    feishu_send_im_message(client, domain, tenant_token, chat_id, "text", json!({ "text": text }))
}

fn feishu_send_media(
    client: &reqwest::blocking::Client, domain: &str, token: &str, chat_id: &str, file: &ImOutboundImage,
) -> Result<(), String> {
    let bytes = file.verified_bytes()?;
    let (field, key, msg_type, fields) = if file.mime_type.starts_with("video/") {
        let mp4 = file.mime_type == "video/mp4";
        ("file", "file_key", if mp4 { "media" } else { "file" },
            vec![("file_type", if mp4 { "mp4" } else { "stream" }), ("file_name", file.filename.as_str())])
    } else {
        ("image", "image_key", "image", vec![("image_type", "message")])
    };
    let (content_type, body) = build_multipart_form_data(&fields, field, &file.filename, &file.mime_type, &bytes);
    let url = format!("{}/open-apis/im/v1/{field}s", domain.trim_end_matches('/'));
    let uploaded = feishu_request(client.post(url).bearer_auth(token).header("Content-Type", content_type).body(body))?;
    let value = uploaded["data"][key].as_str().filter(|s| !s.is_empty()).ok_or("feishu upload missing media key")?;
    feishu_send_im_message(client, domain, token, chat_id, msg_type, json!({ (key): value }))
}

fn parse_feishu_post_content(parsed: &Value) -> (String, Vec<String>) {
    let post_obj = if parsed.get("content").and_then(Value::as_array).is_some() {
        Some(parsed)
    } else {
        parsed.as_object().and_then(|obj| obj.values().find(|v| v.get("content").and_then(Value::as_array).is_some()))
    };
    let Some(post) = post_obj else { return (String::new(), Vec::new()); };
    let mut lines = Vec::new();
    if let Some(title) = first_str(post, &["title"]) {
        lines.push(title.to_string());
    }
    let mut image_keys = Vec::new();
    for para in post.get("content").and_then(Value::as_array).into_iter().flatten() {
        let Some(elems) = para.as_array() else { continue };
        let mut para_text = String::new();
        for elem in elems {
            match elem.get("tag").and_then(Value::as_str).unwrap_or("") {
                "text" | "a" => if let Some(t) = elem.get("text").and_then(Value::as_str) { para_text.push_str(t); },
                "at" => if let Some(name) = elem.get("user_name").or_else(|| elem.get("user_id")).and_then(Value::as_str) {
                    para_text.push('@');
                    para_text.push_str(name);
                },
                "img" if image_keys.len() < MAX_OUTBOUND_IMAGES_PER_TURN => {
                    if let Some(ikey) = first_str(elem, &["image_key"]) {
                        image_keys.push(ikey.to_string());
                    }
                }
                _ => {}
            }
        }
        if !para_text.trim().is_empty() {
            lines.push(para_text.trim().to_string());
        }
    }
    (lines.join("\n"), image_keys)
}

/// Best-effort CardKit v1 streaming card helper.
struct FeishuStreamingCard<'a> {
    client: &'a reqwest::blocking::Client,
    domain: &'a str,
    tenant_token: &'a str,
    card_id: String,
    sequence: u64,
}

impl<'a> FeishuStreamingCard<'a> {
    fn create_and_send(
        client: &'a reqwest::blocking::Client,
        domain: &'a str,
        tenant_token: &'a str,
        chat_id: &str,
    ) -> Option<Self> {
        let card_json = json!({
            "schema": "2.0",
            "config": { "streaming_mode": true },
            "body": { "elements": [{ "tag": "markdown", "element_id": "markdown_1", "content": "⏳ ..." }] }
        });
        let create_url = format!("{}/open-apis/cardkit/v1/cards", domain.trim_end_matches('/'));
        let body = feishu_request(client.post(create_url).bearer_auth(tenant_token)
            .json(&json!({ "type": "card_json", "data": card_json.to_string() }))).ok()?;
        let card_id = body.pointer("/data/card_id")?.as_str()?.to_string();
        feishu_send_im_message(
            client, domain, tenant_token, chat_id, "interactive",
            json!({ "type": "card", "data": { "card_id": card_id } }),
        )
        .ok()?;
        Some(Self { client, domain, tenant_token, card_id, sequence: 1 })
    }

    fn update_content(&mut self, full_text: &str) -> Result<(), String> {
        self.sequence += 1;
        let normalized = crate::messaging_format::markdown_to_feishu_card_md(full_text);
        let url = format!("{}/open-apis/cardkit/v1/cards/{}/elements/markdown_1/content", self.domain.trim_end_matches('/'), self.card_id);
        feishu_request(self.client.put(url).bearer_auth(self.tenant_token)
            .json(&json!({ "content": normalized, "sequence": self.sequence }))).map(drop)
    }

    fn finish(&mut self, final_text: &str) -> Result<(), String> {
        let delivered = self.update_content(final_text);
        self.sequence += 1;
        let url = format!("{}/open-apis/cardkit/v1/cards/{}/settings", self.domain.trim_end_matches('/'), self.card_id);
        // A settings failure alone must not duplicate text already delivered.
        if feishu_request(self.client.patch(url).bearer_auth(self.tenant_token).json(&json!({
            "settings": json!({ "config": { "streaming_mode": false } }).to_string(), "sequence": self.sequence
        }))).is_err() {
            eprintln!("[nola-im] could not close the streaming card");
        }
        delivered
    }
}

fn feishu_request_ws_endpoint(
    client: &reqwest::blocking::Client,
    domain: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, u64), String> {
    let url = format!("{}/callback/ws/endpoint", domain.trim_end_matches('/'));
    let body = feishu_request(client.post(url).json(&json!({ "AppID": app_id, "AppSecret": app_secret })))?;
    let ws_url = body
        .pointer("/data/URL")
        .or_else(|| body.pointer("/data/url"))
        .and_then(Value::as_str)
        .ok_or("feishu ws endpoint missing data.URL")?
        .to_string();
    let ping_interval = body.pointer("/data/ClientConfig/PingInterval").and_then(Value::as_u64).unwrap_or(60).max(10);
    Ok((ws_url, ping_interval))
}

fn feishu_reassemble_payload(
    frame: &FeishuPbFrame,
    frag_buf: &mut HashMap<String, (Instant, usize, Vec<Option<Vec<u8>>>)>,
) -> Option<Vec<u8>> {
    let bytes = frame.payload.as_ref()?.clone();
    let sum = frame.header("sum").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
    let seq = frame.header("seq").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    if sum == 0 || sum > MAX_FEISHU_FRAGMENTS || seq >= sum {
        return None;
    }
    if sum == 1 {
        return (bytes.len() <= MAX_WS_MESSAGE_BYTES).then_some(bytes);
    }
    frag_buf.retain(|_, (ts, _, _)| ts.elapsed() < FEISHU_FRAG_TTL);
    let mid = frame.header("message_id").filter(|id| !id.is_empty())?.to_owned();
    if !frag_buf.contains_key(&mid) && frag_buf.len() >= MAX_FEISHU_FRAG_ENTRIES {
        if let Some(oldest_key) = frag_buf.iter().min_by_key(|(_, (ts, _, _))| *ts).map(|(k, _)| k.clone()) {
            frag_buf.remove(&oldest_key);
        }
    }
    let (_, total, slots) = frag_buf.entry(mid.clone()).or_insert_with(|| (Instant::now(), 0, vec![None; sum]));
    if slots.len() != sum {
        frag_buf.remove(&mid);
        return None;
    }
    *total = total.saturating_sub(slots[seq].as_ref().map_or(0, Vec::len)).saturating_add(bytes.len());
    if *total > MAX_WS_MESSAGE_BYTES {
        frag_buf.remove(&mid);
        return None;
    }
    slots[seq] = Some(bytes);
    if slots.iter().any(Option::is_none) { return None; }

    let (_, size, parts) = frag_buf.remove(&mid)?;
    let mut combined = Vec::with_capacity(size);
    for part in parts { combined.extend(part?); }
    (!combined.is_empty()).then_some(combined)
}

struct FeishuMessage {
    chat_id: String,
    message_id: String,
    sender_id: String,
    text: String,
    image_keys: Vec<String>,
    dedup_key: Option<String>,
}

impl FeishuMessage {
    fn parse(event_json: &Value) -> Option<Self> {
        if event_json.pointer("/header/event_type")?.as_str()? != "im.message.receive_v1" {
            return None;
        }
        let chat_id = first_str(event_json, &["/event/message/chat_id"])?.to_owned();
        let message_id = first_str(event_json, &["/event/message/message_id"]).unwrap_or_default().to_owned();
        let msg_type = event_json.pointer("/event/message/message_type").and_then(Value::as_str).unwrap_or("text");
        let sender_id = first_str(event_json, &["/event/sender/sender_id/open_id", "/event/sender/sender_id/user_id"]).unwrap_or("").to_string();
        let content_raw = event_json.pointer("/event/message/content").and_then(Value::as_str).unwrap_or("");
        let parsed_content = serde_json::from_str::<Value>(content_raw).ok();
        let (text, image_keys) = match msg_type {
            "image" => (
                String::new(),
                parsed_content.as_ref().and_then(|v| v.get("image_key").and_then(Value::as_str)).map(|s| vec![s.to_string()]).unwrap_or_default(),
            ),
            "post" => parsed_content.as_ref().map(parse_feishu_post_content).unwrap_or_default(),
            _ => (
                parsed_content
                    .as_ref()
                    .and_then(|v| v.get("text").and_then(Value::as_str).map(ToString::to_string))
                    .unwrap_or_else(|| content_raw.to_string())
                    .trim()
                    .to_string(),
                Vec::new(),
            ),
        };
        if text.is_empty() && image_keys.is_empty() {
            return None;
        }
        let dedup_key = if message_id.is_empty() {
            first_str(event_json, &["/header/event_id"]).map(|id| format!("feishu:event:{id}"))
        } else {
            Some(format!("feishu:{message_id}"))
        };
        Some(Self { chat_id, message_id, sender_id, text, image_keys, dedup_key })
    }

    /// A running worker must own a slot before we commit the dedup key. The worker
    /// waits for that commit, so a failed spawn or transaction can be retried.
    fn admit(
        self, store: &Store, channel_id: &str,
        run: impl FnOnce(Self, ImAccessDecision) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let Some(start) = ImIngress::Feishu.prepare(move |(message, access)| run(message, access))
            .map_err(|e| e.to_string())? else {
            // A retry of an already admitted event does not need another slot.
            if let Some(key) = &self.dedup_key {
                let value = store.get_kv(&format!("{IM_SEEN_MSGS_KV_PREFIX}{channel_id}"))
                    .map_err(|e| e.to_string())?;
                if seen_im_messages(value).map_err(|e| e.to_string())?.contains(key) { return Ok(()); }
            }
            return Err("turn capacity reached".into());
        };
        let access = store.with_write_tx(|tx| {
            admit_im_message(tx, channel_id, &self.sender_id, self.dedup_key.as_deref())
        }).map_err(|e| e.to_string())?;
        if let Some(access) = access {
            start.send((self, access)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Accept complete Feishu/Lark events locally before acknowledging them. All
/// provider requests, including pairing notices, run off the socket reader.
pub fn run_feishu_ws_session(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    app_id: &str,
    app_secret: &str,
    domain: &str,
    shutdown: &AtomicBool,
) -> Result<(), String> {
    run_feishu_ws_session_with_vault(store, None, caller, route, workspace_root, channel, app_id, app_secret, domain, shutdown, None, None)
}

#[allow(clippy::too_many_arguments)]
fn run_feishu_ws_session_with_vault(
    store: &Store,
    vault: Option<Arc<Vault>>,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    app_id: &str,
    app_secret: &str,
    domain: &str,
    shutdown: &AtomicBool,
    global_shutdown: Option<&AtomicBool>,
    extra_tools: Option<ExtraToolsHook>,
) -> Result<(), String> {
    let client = im_http_client(Duration::from_secs(20))?;
    let (ws_url, mut ping_interval_secs) = feishu_request_ws_endpoint(&client, domain, app_id, app_secret)?;
    let service_id: i32 = Url::parse(&ws_url)
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "service_id").and_then(|(_, v)| v.parse().ok()))
        .unwrap_or(0);

    let mut ws = SyncWsClient::connect(&ws_url)?;
    ws.set_read_timeout(Some(Duration::from_secs(2)));

    let mut seq_counter = 1u64;
    let send_ping = |ws: &mut SyncWsClient, seq: &mut u64| -> Result<(), String> {
        let ping = FeishuPbFrame {
            seq_id: *seq,
            service: service_id,
            method: FEISHU_FRAME_CONTROL,
            headers: vec![("type".into(), "ping".into())],
            ..Default::default()
        };
        *seq += 1;
        ws.send_binary(&ping.encode())
    };

    send_ping(&mut ws, &mut seq_counter)?;
    let mut last_ping = Instant::now();
    let mut frag_buf: HashMap<String, (Instant, usize, Vec<Option<Vec<u8>>>)> = HashMap::new();

    let dispatch = |message: FeishuMessage| {
        let (store_c, vault_c, caller_c, route_c, ws_root_c, ch_c, extra_tools_c) = (
            store.clone(), vault.clone(), Arc::clone(&caller), route.clone(),
            workspace_root.to_path_buf(), channel.clone(), extra_tools.clone(),
        );
        let (domain_c, app_id_c, app_secret_c) = (domain.to_owned(), app_id.to_owned(), app_secret.to_owned());
        let http = client.clone();
        message.admit(store, &channel.id, move |message, access| {
            let FeishuMessage { chat_id, message_id, sender_id, text, image_keys, .. } = message;
            let token = feishu_get_cached_tenant_token(&http, &ch_c.id, &domain_c, &app_id_c, &app_secret_c)?;
            if let ImAccessDecision::PairingRequired { code } = access {
                let notice = pairing_notice_text_for_channel(&ch_c.kind, &ch_c.id, &sender_id, &code);
                return feishu_send_text_message(&http, &domain_c, &token, &chat_id, &notice);
            }
            let mut media = Vec::new();
            for (idx, ikey) in image_keys.iter().enumerate() {
                if is_safe_path_segment(&message_id) && is_safe_path_segment(ikey) {
                    let res_url = format!("{}/open-apis/im/v1/messages/{message_id}/resources/{ikey}?type=image", domain_c.trim_end_matches('/'));
                    if let Ok(mut resp) = http.get(&res_url).bearer_auth(&token).send() {
                        if let Some(bytes) = read_bounded_bytes(&mut resp, MAX_INBOUND_IMAGE_BYTES) {
                            if let Some(att) = build_image_media_attachment(&bytes, &format!("feishu-image-{}.png", idx + 1)) {
                                media.push(att);
                            }
                        }
                    }
                }
            }
            if !image_keys.is_empty() && media.is_empty() && text.is_empty() {
                return feishu_send_text_message(&http, &domain_c, &token, &chat_id, image_download_failed_notice(&store_c, &ch_c, &chat_id));
            }
            let mut card = FeishuStreamingCard::create_and_send(&http, &domain_c, &token, &chat_id);
            let mut last_edit = Instant::now();
            let turn_res = run_im_agent_turn_with_media_and_vault(
                &store_c, vault_c.as_deref(), caller_c, route_c, &ws_root_c, &ch_c, &chat_id, &sender_id, &text, media, extra_tools_c.as_ref(),
                |acc| {
                    if let Some(ref mut c) = card {
                        if !acc.trim().is_empty() && last_edit.elapsed() >= Duration::from_millis(STREAM_EDIT_INTERVAL_MS) {
                            let _ = c.update_content(acc);
                            last_edit = Instant::now();
                        }
                    }
                },
            );
            let reply = ImTurnOutput::for_delivery(&store_c, &ch_c, &chat_id, turn_res);
            if !card.is_some_and(|mut card| card.finish(&reply.text).is_ok()) {
                for chunk in crate::messaging_format::split_markdown_chunks(&reply.text, 3800) {
                    feishu_send_text_message(&http, &domain_c, &token, &chat_id, &chunk)?;
                }
            }
            reply.send_media(|file| feishu_send_media(&http, &domain_c, &token, &chat_id, file))?;
            Ok(())
        })
    };

    let mut last_rx = Instant::now();
    while !shutdown.load(Ordering::Relaxed)
        && !global_shutdown.is_some_and(|g| g.load(Ordering::Relaxed))
    {
        let pong_deadline = Duration::from_secs(ping_interval_secs.saturating_mul(2).max(30));
        if last_rx.elapsed() > pong_deadline {
            return Err("feishu ws pong timeout (silent network blackhole)".into());
        }
        if last_ping.elapsed() >= Duration::from_secs(ping_interval_secs) {
            send_ping(&mut ws, &mut seq_counter)?;
            last_ping = Instant::now();
        }
        match ws.read_message()? {
            None => continue,
            Some(WsMessage::Close) => break,
            Some(WsMessage::Ping(p)) => {
                last_rx = Instant::now();
                let _ = ws.send_pong(&p);
            }
            Some(WsMessage::Pong(_)) | Some(WsMessage::Text(_)) => {
                last_rx = Instant::now();
            }
            Some(WsMessage::Binary(raw)) => {
                last_rx = Instant::now();
                let Ok(frame) = FeishuPbFrame::decode(&raw) else { continue };
                if frame.method == FEISHU_FRAME_CONTROL {
                    if frame.header("type") == Some("pong") {
                        if let Some(pi) = frame
                            .payload
                            .as_deref()
                            .and_then(|p| serde_json::from_slice::<Value>(p).ok())
                            .and_then(|v| v.get("PingInterval").and_then(Value::as_u64))
                        {
                            ping_interval_secs = pi.max(10);
                        }
                    }
                    continue;
                }
                if frame.method != FEISHU_FRAME_DATA {
                    continue;
                }

                let Some(payload) = feishu_reassemble_payload(&frame, &mut frag_buf) else { continue };
                let started = Instant::now();
                let accepted = match serde_json::from_slice::<Value>(&payload) {
                    Err(_) => false,
                    Ok(event) => match FeishuMessage::parse(&event) {
                        None => true, // Unsubscribed event kinds have no work to schedule.
                        Some(message) => dispatch(message).is_ok(),
                    },
                };
                // The platform retries a non-200 response. Do not acknowledge partial frames.
                let mut ack = frame;
                let code = if accepted { 200 } else { 500 };
                ack.payload = Some(json!({"code": code, "headers": {}, "data": []}).to_string().into_bytes());
                ack.headers.push(("biz_rt".into(), started.elapsed().as_millis().to_string()));
                ws.send_binary(&ack.encode())?;
            }
        }
    }
    Ok(())
}

// ============================================================================
// 5. Personal WeChat Official Tencent iLink Bot API (QR Login + Long-Poll)
// ============================================================================

const DEFAULT_WEIXIN_CDN_BASE: &str = "https://novac2c.cdn.weixin.qq.com/c2c";

fn ilink_random_wechat_uin() -> String {
    let mut b = [0u8; 4];
    let _ = SystemRandom::new().fill(&mut b);
    BASE64.encode(u32::from_be_bytes(b).to_string().as_bytes())
}

fn ilink_base_info() -> Value {
    json!({
        "channel_version": "2.4.8",
        "bot_agent": format!("Nola/{}", env!("CARGO_PKG_VERSION")),
    })
}

fn weixin_effective_base(base_url: Option<&str>) -> &str {
    base_url.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_WEIXIN_ILINK_BASE).trim_end_matches('/')
}

fn weixin_cdn_base(base_url: &str) -> &str {
    if is_loopback_http_url(base_url) { base_url.trim_end_matches('/') } else { DEFAULT_WEIXIN_CDN_BASE }
}

fn ilink_authed_post(
    client: &reqwest::blocking::Client,
    url: &str,
    bot_token: &str,
    body: &Value,
) -> Result<Value, String> {
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("iLink-App-Id", "bot")
        .header("AuthorizationType", "ilink_bot_token")
        .header("Authorization", format!("Bearer {bot_token}"))
        .header("X-WECHAT-UIN", ilink_random_wechat_uin())
        .json(body)
        .send()
        .map_err(|e| format!("weixin ilink request failed: {e}"))?;
    let status = resp.status();
    let raw = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("weixin ilink HTTP {status}: {}", truncate_upstream_error(&raw)));
    }
    if raw.trim().is_empty() {
        return Ok(json!({ "ret": 0 }));
    }
    serde_json::from_str(&raw).map_err(|e| format!("weixin ilink invalid JSON: {e}"))
}

fn weixin_send_item_message(
    client: &reqwest::blocking::Client,
    base_url: &str,
    bot_token: &str,
    to_user_id: &str,
    context_token: Option<&str>,
    client_prefix: &str,
    item: Value,
) -> Result<i64, String> {
    let url = format!("{}/ilink/bot/sendmessage", base_url.trim_end_matches('/'));
    let mut msg = json!({
        "from_user_id": "",
        "to_user_id": to_user_id,
        "client_id": format!("{client_prefix}{}", new_id()),
        "message_type": 2,
        "message_state": 2,
        "item_list": [item],
    });
    if let Some(ct) = context_token.filter(|s| !s.is_empty()) {
        msg["context_token"] = json!(ct);
    }
    let res = ilink_authed_post(client, &url, bot_token, &json!({ "msg": msg, "base_info": ilink_base_info() }))?;
    Ok(res.get("ret").and_then(Value::as_i64).unwrap_or(0))
}

fn weixin_ilink_start_qr_login_inner(
    base_url: Option<&str>,
    saved_base_url: Option<&str>,
    local_tokens: &[String],
) -> Result<Value, String> {
    let base = weixin_effective_base(base_url);
    validate_weixin_url_origin(base, saved_base_url).map_err(|e| format!("invalid weixin base_url: {e}"))?;
    let client = im_http_client(Duration::from_secs(15))?;
    let resp = client
        .post(format!("{base}/ilink/bot/get_bot_qrcode?bot_type=3"))
        .header("Content-Type", "application/json")
        .header("iLink-App-Id", "bot")
        .json(&json!({ "local_token_list": local_tokens }))
        .send()
        .map_err(|e| format!("weixin get_bot_qrcode failed: {e}"))?;
    let status = resp.status();
    let raw = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("weixin get_bot_qrcode HTTP {status}: {}", truncate_upstream_error(&raw)));
    }
    let body: Value = serde_json::from_str(&raw).map_err(|e| format!("weixin qr invalid JSON: {e}"))?;
    let qrcode = body.get("qrcode").and_then(Value::as_str).ok_or("weixin qr response missing qrcode")?;
    Ok(json!({
        "qrcode": qrcode,
        "qrcode_img_content": body.get("qrcode_img_content").and_then(Value::as_str).unwrap_or(""),
        "base_url": base,
    }))
}

/// Step 1 of WeChat iLink QR login: fetch QR code token and scannable URL.
pub fn weixin_ilink_start_qr_login(base_url: Option<&str>, local_tokens: &[String]) -> Result<Value, String> {
    weixin_ilink_start_qr_login_inner(base_url, None, local_tokens)
}

/// Step 1 of WeChat iLink QR login scoped to a saved channel (permits an explicitly
/// configured loopback `weixin_base_url` while blocking arbitrary SSRF targets).
pub fn weixin_ilink_start_qr_login_for_channel(
    store: &Store,
    channel_id: &str,
    base_url: Option<&str>,
    local_tokens: &[String],
) -> Result<Value, String> {
    let cfg = load_im_channel_config(store, channel_id);
    weixin_ilink_start_qr_login_inner(base_url, cfg.weixin_base_url.as_deref(), local_tokens)
}

/// Step 2 of WeChat iLink QR login: poll QR status and persist `bot_token` to Vault on confirm.
pub fn weixin_ilink_poll_qr_status(
    store: &Store,
    vault: Option<&Vault>,
    channel_id: &str,
    base_url: Option<&str>,
    qrcode: &str,
) -> Result<Value, String> {
    let saved_cfg = store.with_read_snapshot(|view| read_channel_config(view, channel_id))
        .map_err(|e| e.to_string())?;
    let base = weixin_effective_base(base_url);
    validate_weixin_url_origin(base, saved_cfg.weixin_base_url.as_deref())
        .map_err(|e| format!("invalid weixin base_url: {e}"))?;
    let client = im_http_client(Duration::from_secs(40))?;
    let resp = client
        .get(format!("{base}/ilink/bot/get_qrcode_status?qrcode={}", url_encode(qrcode)))
        .header("iLink-App-ClientVersion", "1")
        .send()
        .map_err(|e| format!("weixin get_qrcode_status failed: {e}"))?;
    let status = resp.status();
    let raw = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("weixin get_qrcode_status HTTP {status}: {}", truncate_upstream_error(&raw)));
    }
    let body: Value = serde_json::from_str(&raw).map_err(|e| format!("weixin qr status invalid JSON: {e}"))?;
    let qr_status = body.get("status").and_then(Value::as_str).unwrap_or("wait").to_string();

    if qr_status == "confirmed" {
        let bot_token = first_str(&body, &["bot_token"]).ok_or("weixin_missing_bot_token")?;
        let vault = vault.ok_or("vault_unavailable")?;
        let new_base = first_str(&body, &["baseurl"]);
        if let Some(url) = new_base {
            validate_weixin_url_origin(url, saved_cfg.weixin_base_url.as_deref())
                .map_err(|e| format!("invalid weixin base_url: {e}"))?;
        }
        vault.set_secret(&format!("{CANONICAL_CHANNEL_SECRET_PREFIX}{channel_id}"), bot_token)
            .map_err(|e| e.to_string())?;
        // The poll can take 40 seconds. Merge the account and owner into the latest
        // access policy under the writer lock, including approvals made during login.
        update_im_channel_config(store, channel_id, |cfg| {
            if let Some(new_base) = new_base {
                cfg.weixin_base_url = Some(new_base.to_string());
            } else if cfg.weixin_base_url.is_none() {
                cfg.weixin_base_url = Some(base.to_string());
            }
            if let Some(acc) = first_str(&body, &["ilink_bot_id"]) {
                cfg.weixin_account_id = Some(acc.to_string());
            }
            if let Some(owner) = first_str(&body, &["ilink_user_id"]) {
                if !cfg.allowed_users.iter().any(|u| u.trim() == owner) {
                    cfg.allowed_users.push(owner.to_string());
                }
            }
        }).map_err(|e| e.to_string())?;
    }

    Ok(json!({
        "status": qr_status,
        "confirmed": qr_status == "confirmed",
        "ilink_bot_id": body.get("ilink_bot_id").cloned().unwrap_or(Value::Null),
        "ilink_user_id": body.get("ilink_user_id").cloned().unwrap_or(Value::Null),
        "baseurl": body.get("baseurl").cloned().unwrap_or(Value::Null),
        "redirect_host": body.get("redirect_host").cloned().unwrap_or(Value::Null),
    }))
}

pub fn weixin_ilink_send_text(
    client: &reqwest::blocking::Client,
    base_url: &str,
    bot_token: &str,
    to_user_id: &str,
    context_token: Option<&str>,
    text: &str,
) -> Result<(), String> {
    let formatted = crate::messaging_format::markdown_to_wechat_plain(text);
    for chunk in crate::messaging_format::split_markdown_chunks(&formatted, 1800) {
        let ret = weixin_send_item_message(
            client, base_url, bot_token, to_user_id, context_token, "nola-wx-",
            json!({ "type": 1, "text_item": { "text": chunk } }),
        )?;
        if ret != 0 {
            return Err(format!("weixin sendmessage failed ret={ret}"));
        }
    }
    Ok(())
}

pub fn weixin_ilink_send_video(
    client: &reqwest::blocking::Client,
    base_url: &str,
    saved_base_url: Option<&str>,
    bot_token: &str,
    to_user_id: &str,
    context_token: Option<&str>,
    vid: &ImOutboundVideo,
) -> Result<(), String> {
    let raw = vid.verified_bytes()?;
    let mut aes_key = [0u8; 16];
    SystemRandom::new().fill(&mut aes_key).map_err(|_| "failed to generate random AES key")?;
    let encrypted = aes128_ecb_pkcs7_encrypt(&raw, &aes_key);
    let filesize = encrypted.len();
    let filekey = format!("nola-vid-{}", new_id().replace('-', ""));

    let get_url = format!("{}/ilink/bot/getuploadurl", base_url.trim_end_matches('/'));
    let upload_meta = ilink_authed_post(
        client,
        &get_url,
        bot_token,
        &json!({
            "filekey": filekey, "media_type": 2, "to_user_id": to_user_id,
            "rawsize": raw.len(), "rawfilemd5": md5_hex(&raw), "filesize": filesize,
            "no_need_thumb": true, "aeskey": hex::encode(aes_key), "base_info": ilink_base_info(),
        }),
    )?;
    let ret = upload_meta.get("ret").and_then(Value::as_i64).unwrap_or(0);
    if ret != 0 {
        return Err(format!("weixin getuploadurl(video) failed ret={ret}"));
    }
    let upload_param = first_str(&upload_meta, &["upload_param"]).unwrap_or("").to_string();
    let upload_url = first_str(&upload_meta, &["upload_full_url"])
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "{}/upload?encrypted_query_param={}&filekey={}",
                weixin_cdn_base(base_url),
                url_encode(&upload_param),
                url_encode(&filekey)
            )
        });
    let (valid_upload_url, upload_pin) = validate_weixin_url_origin(&upload_url, saved_base_url)
        .map_err(|e| format!("weixin video upload URL rejected: {e}"))?;
    let upload_client = weixin_pinned_client(client, upload_pin, 120)?;
    let upload_resp = upload_client
        .post(valid_upload_url)
        .header("Content-Type", "application/octet-stream")
        .body(encrypted)
        .send()
        .map_err(|e| format!("weixin video CDN upload failed: {e}"))?;
    if !upload_resp.status().is_success() {
        return Err(format!("weixin video CDN upload HTTP {}", upload_resp.status()));
    }
    let header_param = upload_resp
        .headers()
        .get("x-encrypted-param")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let body_param = upload_resp
        .json::<Value>()
        .ok()
        .and_then(|v| first_str(&v, &["encrypt_query_param", "encrypted_query_param"]).map(ToString::to_string));
    let download_param = header_param.or(body_param).unwrap_or(upload_param);
    if download_param.is_empty() {
        return Err("weixin video CDN upload returned empty encrypted param".into());
    }
    let send_ret = weixin_send_item_message(
        client, base_url, bot_token, to_user_id, context_token, "nola-wx-vid-",
        json!({
            "type": 5,
            "video_item": {
                "media": { "encrypt_query_param": download_param, "aes_key": BASE64.encode(aes_key), "encrypt_type": 1 },
                "video_size": filesize
            }
        }),
    )?;
    if send_ret != 0 {
        return Err(format!("weixin sendmessage video failed ret={send_ret}"));
    }
    Ok(())
}

pub fn weixin_ilink_send_image(
    client: &reqwest::blocking::Client,
    base_url: &str,
    saved_base_url: Option<&str>,
    bot_token: &str,
    to_user_id: &str,
    context_token: Option<&str>,
    img: &ImOutboundImage,
) -> Result<(), String> {
    let raw = img.verified_bytes()?;
    let mut aes_key = [0u8; 16];
    SystemRandom::new().fill(&mut aes_key).map_err(|_| "failed to generate random AES key")?;
    let encrypted = aes128_ecb_pkcs7_encrypt(&raw, &aes_key);
    let filesize = encrypted.len();
    let filekey = format!("nola-img-{}", new_id().replace('-', ""));

    let get_url = format!("{}/ilink/bot/getuploadurl", base_url.trim_end_matches('/'));
    let upload_meta = ilink_authed_post(
        client,
        &get_url,
        bot_token,
        &json!({
            "filekey": filekey, "media_type": 1, "to_user_id": to_user_id,
            "rawsize": raw.len(), "rawfilemd5": md5_hex(&raw), "filesize": filesize,
            "no_need_thumb": true, "aeskey": hex::encode(aes_key), "base_info": ilink_base_info(),
        }),
    )?;
    let ret = upload_meta.get("ret").and_then(Value::as_i64).unwrap_or(0);
    if ret != 0 {
        return Err(format!("weixin getuploadurl failed ret={ret}"));
    }

    let upload_param = first_str(&upload_meta, &["upload_param"]).unwrap_or("").to_string();
    let upload_url = first_str(&upload_meta, &["upload_full_url"])
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "{}/upload?encrypted_query_param={}&filekey={}",
                weixin_cdn_base(base_url),
                url_encode(&upload_param),
                url_encode(&filekey)
            )
        });
    let (valid_upload_url, upload_pin) = validate_weixin_url_origin(&upload_url, saved_base_url)
        .map_err(|e| format!("weixin upload URL rejected: {e}"))?;

    let upload_client = weixin_pinned_client(client, upload_pin, 60)?;
    let upload_resp = upload_client
        .post(valid_upload_url)
        .header("Content-Type", "application/octet-stream")
        .body(encrypted)
        .send()
        .map_err(|e| format!("weixin CDN upload failed: {e}"))?;
    if !upload_resp.status().is_success() {
        return Err(format!("weixin CDN upload HTTP {}", upload_resp.status()));
    }
    let header_param = upload_resp
        .headers()
        .get("x-encrypted-param")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let body_param = upload_resp
        .json::<Value>()
        .ok()
        .and_then(|v| first_str(&v, &["encrypt_query_param", "encrypted_query_param"]).map(ToString::to_string));
    let download_param = header_param.or(body_param).unwrap_or(upload_param);
    if download_param.is_empty() {
        return Err("weixin CDN upload returned empty encrypted param".into());
    }

    let send_ret = weixin_send_item_message(
        client, base_url, bot_token, to_user_id, context_token, "nola-wx-img-",
        json!({
            "type": 2,
            "image_item": {
                "media": { "encrypt_query_param": download_param, "aes_key": BASE64.encode(aes_key), "encrypt_type": 1 },
                "mid_size": filesize
            }
        }),
    )?;
    if send_ret != 0 {
        return Err(format!("weixin sendmessage image failed ret={send_ret}"));
    }
    Ok(())
}

enum WeixinPendingImage {
    DirectUrl(String),
    EncryptedCdn { encrypt_query_param: String, aes_key: [u8; 16], cdn_base: String },
}

fn weixin_download_pending_image(
    media_client: &reqwest::blocking::Client,
    pending: &WeixinPendingImage,
    saved_base_url: Option<&str>,
    idx: usize,
) -> Option<MediaAttachment> {
    let fname = format!("weixin-image-{}.png", idx + 1);
    match pending {
        WeixinPendingImage::DirectUrl(raw_url) => {
            let (valid_url, pin) = validate_weixin_url_origin(raw_url, saved_base_url).ok()?;
            let dl_client = weixin_pinned_client(media_client, pin, 30).ok()?;
            let mut resp = dl_client.get(valid_url).send().ok()?;
            let bytes = read_bounded_bytes(&mut resp, MAX_INBOUND_IMAGE_BYTES)?;
            build_image_media_attachment(&bytes, &fname)
        }
        WeixinPendingImage::EncryptedCdn { encrypt_query_param, aes_key, cdn_base } => {
            let download_url = format!("{cdn_base}/download?encrypted_query_param={}", url_encode(encrypt_query_param));
            let (valid_url, pin) = validate_weixin_url_origin(&download_url, saved_base_url).ok()?;
            let dl_client = weixin_pinned_client(media_client, pin, 30).ok()?;
            let mut resp = dl_client.get(valid_url).send().ok()?;
            let enc_bytes = read_bounded_bytes(&mut resp, MAX_INBOUND_IMAGE_BYTES + 31)?;
            let plain = aes128_ecb_pkcs7_decrypt(&enc_bytes, aes_key).ok()?;
            build_image_media_attachment(&plain, &fname)
        }
    }
}

fn weixin_non_zero_id_str(v: Option<&Value>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if !t.is_empty() && t != "0" {
            return Some(t.to_string());
        }
        return None;
    }
    if let Some(n) = v.as_i64().filter(|&n| n != 0) {
        return Some(n.to_string());
    }
    if let Some(n) = v.as_u64().filter(|&n| n != 0) {
        return Some(n.to_string());
    }
    None
}

fn weixin_inbound_dedup_key(
    msg: &Value,
    from_user: &str,
    text: &str,
    pending_images: &[WeixinPendingImage],
) -> Option<String> {
    if let Some(mid) = weixin_non_zero_id_str(msg.get("message_id").or_else(|| msg.get("msg_id"))) {
        return Some(format!("mid:{mid}"));
    }
    if let Some(seq) = weixin_non_zero_id_str(msg.get("seq")) {
        return Some(format!("seq:{from_user}:{seq}"));
    }
    if let Some(ts) = weixin_non_zero_id_str(msg.get("create_time_ms")) {
        let mut hasher = Sha256::new();
        hasher.update(from_user.as_bytes());
        hasher.update(b"\0");
        hasher.update(ts.as_bytes());
        hasher.update(b"\0");
        hasher.update(text.as_bytes());
        for img in pending_images {
            hasher.update(b"\0");
            match img {
                WeixinPendingImage::DirectUrl(u) => hasher.update(u.as_bytes()),
                WeixinPendingImage::EncryptedCdn { encrypt_query_param, .. } => {
                    hasher.update(encrypt_query_param.as_bytes());
                }
            }
        }
        let digest = hex::encode(hasher.finalize());
        return Some(format!("ts:{from_user}:{ts}:{}", &digest[..12]));
    }
    None
}

/// Run one WeChat iLink `getupdates` long-poll cycle for a channel.
/// Persists `get_updates_buf` and per-user `context_token` across restarts.
pub fn poll_weixin_ilink_once(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    bot_token: &str,
    timeout_ms: u64,
) -> Result<(usize, u64), String> {
    poll_weixin_ilink_once_with_vault(store, None, caller, route, workspace_root, channel, bot_token, timeout_ms, None)
}

fn poll_weixin_ilink_once_with_vault(
    store: &Store,
    vault: Option<&Vault>,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    bot_token: &str,
    timeout_ms: u64,
    extra_tools: Option<&ExtraToolsHook>,
) -> Result<(usize, u64), String> {
    let cfg = load_im_channel_config(store, &channel.id);
    let base_url = weixin_effective_base(cfg.weixin_base_url.as_deref());
    let buf_key = format!("{WEIXIN_BUF_KV_PREFIX}{}", channel.id);
    let prior_buf = store.get_kv(&buf_key).map_err(|e| e.to_string())?;
    let cur_buf: String = prior_buf.clone().map(serde_json::from_value).transpose().map_err(|e| e.to_string())?.unwrap_or_default();
    let client = im_http_client(Duration::from_millis(timeout_ms + 10_000))?;

    let url = format!("{base_url}/ilink/bot/getupdates");
    let res = ilink_authed_post(&client, &url, bot_token, &json!({ "get_updates_buf": cur_buf, "base_info": ilink_base_info() }))?;
    let ret = res.get("ret").and_then(Value::as_i64).unwrap_or(0);
    let errcode = res.get("errcode").and_then(Value::as_i64).unwrap_or(0);
    if ret == -14 || errcode == -14 {
        return Err("weixin_ilink_session_expired (-14): re-scan QR code to re-authenticate".into());
    }
    if ret != 0 {
        return Err(format!("weixin getupdates error ret={ret}: {res}"));
    }

    let next_timeout_ms = res.get("longpolling_timeout_ms").and_then(Value::as_u64).unwrap_or(35_000).clamp(5_000, 60_000);
    let msgs = res.get("msgs").and_then(Value::as_array).cloned().unwrap_or_default();
    let default_cdn_base = weixin_cdn_base(base_url);

    let mut processed = 0usize;
    for msg in msgs {
        if msg.get("message_type").and_then(Value::as_i64).unwrap_or(1) != 1 {
            continue;
        }
        let Some(from_user) = first_str(&msg, &["from_user_id"]).map(ToString::to_string) else { continue };
        let mut text_parts = Vec::new();
        let mut pending_images = Vec::new();
        for item in msg.get("item_list").and_then(Value::as_array).into_iter().flatten() {
            match item.get("type").and_then(Value::as_i64).unwrap_or(0) {
                1 => if let Some(t) = first_str(item, &["/text_item/text"]) { text_parts.push(t.to_string()); },
                2 => {
                    let enc = first_str(item, &["/image_item/media/encrypt_query_param"]);
                    let aes = first_str(item, &["/image_item/aeskey", "/image_item/media/aes_key", "/image_item/aes_key"]);
                    if let (Some(param), Some(aes_key)) = (enc, aes.and_then(decode_weixin_aes_key)) {
                        let cdn_base = first_str(item, &["/image_item/media/cdn_base_url"]).unwrap_or(default_cdn_base).trim_end_matches('/').to_string();
                        pending_images.push(WeixinPendingImage::EncryptedCdn { encrypt_query_param: param.to_string(), aes_key, cdn_base });
                    } else if let Some(u) = first_str(item, &["/image_item/media/full_url", "/image_item/url"]) {
                        pending_images.push(WeixinPendingImage::DirectUrl(u.to_string()));
                    }
                }
                3 => if let Some(t) = first_str(item, &["/voice_item/text", "/voice_item/asr_text"]) { text_parts.push(t.to_string()); },
                _ => {}
            }
        }
        let text = text_parts.join("\n");
        if text.is_empty() && pending_images.is_empty() {
            continue;
        }
        let key = weixin_inbound_dedup_key(&msg, &from_user, &text, &pending_images);
        let ctx_key = format!("{WEIXIN_CTX_KV_PREFIX}{}:{}", channel.id, sanitize_session_segment(&from_user));
        let Some((access, effective_ctx)) = store.with_write_tx(|tx| {
            let Some(access) = admit_im_message(tx, &channel.id, &from_user, key.as_deref())? else { return Ok(None) };
            let ctx: Option<String> = if let Some(token) = msg.get("context_token").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                tx.set_kv(&ctx_key, &json!(token))?;
                Some(token.to_owned())
            } else {
                tx.get_kv(&ctx_key)?.map(serde_json::from_value).transpose()?
            };
            Ok(Some((access, ctx)))
        }).map_err(|e| e.to_string())? else { continue };
        if let ImAccessDecision::PairingRequired { code } = access {
            let notice = pairing_notice_text_for_channel(&channel.kind, &channel.id, &from_user, &code);
            weixin_ilink_send_text(&client, base_url, bot_token, &from_user, effective_ctx.as_deref(), &notice)?;
            processed += 1;
            continue;
        }

        let mut media = Vec::new();
        if !pending_images.is_empty() {
            if let Ok(media_client) = im_http_client(Duration::from_secs(20)) {
                for (idx, pending) in pending_images.iter().enumerate() {
                    if let Some(att) = weixin_download_pending_image(&media_client, pending, cfg.weixin_base_url.as_deref(), idx) {
                        media.push(att);
                    }
                }
            }
        }
        if !pending_images.is_empty() && media.is_empty() && text.is_empty() {
            weixin_ilink_send_text(&client, base_url, bot_token, &from_user, effective_ctx.as_deref(), image_download_failed_notice(store, channel, &from_user))?;
            processed += 1;
            continue;
        }
        if text.is_empty() && media.is_empty() {
            continue;
        }

        let turn_res = run_im_agent_turn_with_media_and_vault(
            store, vault, Arc::clone(&caller), route.clone(), workspace_root, channel, &from_user, &from_user, &text, media, extra_tools, |_| {},
        );
        let reply = ImTurnOutput::for_delivery(store, channel, &from_user, turn_res);
        weixin_ilink_send_text(&client, base_url, bot_token, &from_user, effective_ctx.as_deref(), &reply.text)?;
        reply.send_media(|file| {
            let send = if file.mime_type.starts_with("video/") { weixin_ilink_send_video } else { weixin_ilink_send_image };
            send(&client, base_url, cfg.weixin_base_url.as_deref(), bot_token, &from_user, effective_ctx.as_deref(), file)
        })?;
        processed += 1;
    }

    // Advance only after the batch was accepted. A retry skips the messages already claimed.
    if let Some(next_buf) = res.get("get_updates_buf").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        store.with_write_tx(|tx| {
            // A slower concurrent poll must not undo a newer cursor.
            if tx.get_kv(&buf_key)? == prior_buf { tx.set_kv(&buf_key, &json!(next_buf))?; }
            Ok(())
        }).map_err(|e| e.to_string())?;
    }
    Ok((processed, next_timeout_ms))
}

// ============================================================================
// 6. Multi-Channel Persistent Gateway Runner (Used by WebHost Worker & CLI)
// ============================================================================

fn is_im_stopped(a: &AtomicBool, b: &AtomicBool) -> bool {
    a.load(Ordering::Relaxed) || b.load(Ordering::Relaxed)
}

fn sleep_interruptible(secs: u64, a: &AtomicBool, b: &AtomicBool) {
    for _ in 0..secs {
        if is_im_stopped(a, b) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

struct ActiveChannelWorker {
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    config_fingerprint: String,
}

fn channel_worker_fingerprint(kind: &str, secret_val: &str, cfg: &ImChannelConfig) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(b"\0");
    h.update(secret_val.as_bytes());
    h.update(b"\0");
    h.update(cfg.telegram_api_base.as_deref().unwrap_or("").trim().as_bytes());
    h.update(b"\0");
    h.update(cfg.feishu_app_id.as_deref().unwrap_or("").trim().as_bytes());
    h.update(b"\0");
    h.update(cfg.feishu_domain.as_deref().unwrap_or("").trim().as_bytes());
    h.update(b"\0");
    h.update(cfg.weixin_base_url.as_deref().unwrap_or("").trim().as_bytes());
    hex::encode(h.finalize())
}

struct WorkerExitGuard {
    lease: Option<nola_store::ExclusiveResourceLease>,
    finished: Arc<AtomicBool>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        // Release the cross-process/in-process channel lease BEFORE marking finished
        // so the next reconcile pass can immediately acquire it cleanly.
        drop(self.lease.take());
        self.finished.store(true, Ordering::Release);
    }
}

/// Maintain dedicated background threads for all enabled long-connection / long-poll
/// IM channels (Telegram, Feishu/Lark WebSocket, WeChat iLink) without blocking each other.
pub struct ImGatewaySupervisor {
    active: Mutex<HashMap<String, ActiveChannelWorker>>,
    extra_tools: Option<ExtraToolsHook>,
}

impl ImGatewaySupervisor {
    pub fn new() -> Self {
        Self { active: Mutex::new(HashMap::new()), extra_tools: None }
    }

    pub fn with_extra_tools(mut self, hook: ExtraToolsHook) -> Self {
        self.extra_tools = Some(hook);
        self
    }

    pub fn reconcile<F>(
        &self,
        store: &Store,
        vault: Option<Arc<Vault>>,
        workspace_root: &Path,
        route_provider: Arc<F>,
        caller_provider: Arc<dyn Fn() -> Arc<dyn ModelCaller> + Send + Sync>,
        global_shutdown: &Arc<AtomicBool>,
    ) where
        F: Fn() -> Option<ModelRouteConfig> + Send + Sync + 'static,
    {
        let channels: Vec<MessagingChannel> = store.list_module_records(KIND_MESSAGING).unwrap_or_default();
        let mut desired_fingerprints: HashMap<String, String> = HashMap::new();
        for ch in channels.iter().filter(|c| c.enabled) {
            let kind = ch.kind.trim().to_ascii_lowercase();
            if let Some(secret_val) = resolve_channel_secret(store, vault.as_ref(), &ch.id) {
                let cfg = load_im_channel_config(store, &ch.id);
                desired_fingerprints.insert(ch.id.clone(), channel_worker_fingerprint(&kind, &secret_val, &cfg));
            }
        }

        let Ok(mut guard) = self.active.lock() else { return };
        // Remove exited workers; for disabled channels or channels whose credentials/config changed
        // (e.g. WeChat QR re-login after -14 or token rotation), signal stop and keep the entry until
        // the old thread exits so re-spawning never creates a competing duplicate poller.
        guard.retain(|id, worker| {
            if worker.finished.load(Ordering::Acquire) {
                return false;
            }
            if desired_fingerprints.get(id).map(String::as_str) != Some(worker.config_fingerprint.as_str()) {
                worker.stop.store(true, Ordering::Relaxed);
            }
            true
        });

        for ch in channels {
            if !ch.enabled || guard.contains_key(&ch.id) {
                continue;
            }
            let kind = ch.kind.trim().to_ascii_lowercase();
            let Some(secret_val) = resolve_channel_secret(store, vault.as_ref(), &ch.id) else { continue };
            let cfg = load_im_channel_config(store, &ch.id);
            let config_fingerprint = channel_worker_fingerprint(&kind, &secret_val, &cfg);
            let supported = match kind.as_str() {
                "telegram" | "weixin" | "wechat" => true,
                "feishu" | "lark" => cfg.feishu_app_id.as_deref().is_some_and(|s| !s.trim().is_empty()),
                _ => false,
            };
            if !supported {
                continue;
            }
            let Some(channel_lease) =
                nola_store::ExclusiveResourceLease::try_acquire(store, "im-channel", &ch.id)
            else {
                continue;
            };

            let ch_stop = Arc::new(AtomicBool::new(false));
            let ch_finished = Arc::new(AtomicBool::new(false));
            let (store_c, vault_c, ws_root_c, route_fn, caller_fn, global_stop, extra_tools_c) = (
                store.clone(), vault.clone(), workspace_root.to_path_buf(),
                Arc::clone(&route_provider), Arc::clone(&caller_provider),
                Arc::clone(global_shutdown), self.extra_tools.clone(),
            );
            let worker_stop = Arc::clone(&ch_stop);
            let worker_finished = Arc::clone(&ch_finished);
            let ch_id = ch.id.clone();

            let spawned = std::thread::Builder::new()
                .name(format!("nola-im-{kind}-{}", ch.id.chars().take(8).collect::<String>()))
                .spawn(move || {
                    let _exit_guard = WorkerExitGuard {
                        lease: Some(channel_lease),
                        finished: worker_finished,
                    };
                    let _cancel_scope = ImTurnCancelScope::enter(Arc::clone(&worker_stop));
                    if kind == "telegram" {
                        let api_base = cfg.telegram_api_base.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_TELEGRAM_API_BASE);
                        telegram_register_bot_commands(api_base, &secret_val);
                    }
                    let mut wx_timeout_ms = 35_000u64;
                    while !is_im_stopped(&global_stop, &worker_stop) {
                        let Some(route) = route_fn() else {
                            sleep_interruptible(3, &global_stop, &worker_stop);
                            continue;
                        };
                        let caller = caller_fn();
                        match kind.as_str() {
                            "telegram" => {
                                if poll_telegram_long_once_with_vault(&store_c, vault_c.as_deref(), caller, route, &ws_root_c, &ch, &secret_val, 25, extra_tools_c.as_ref()).is_err() {
                                    sleep_interruptible(3, &global_stop, &worker_stop);
                                }
                            }
                            "feishu" | "lark" => {
                                let app_id = cfg.feishu_app_id.clone().unwrap_or_default();
                                let default_dom = if kind == "lark" { DEFAULT_LARK_DOMAIN } else { DEFAULT_FEISHU_DOMAIN };
                                let domain = cfg.feishu_domain.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(default_dom);
                                let _ = run_feishu_ws_session_with_vault(&store_c, vault_c.clone(), caller, route, &ws_root_c, &ch, &app_id, &secret_val, domain, &worker_stop, Some(&global_stop), extra_tools_c.clone());
                                sleep_interruptible(3, &global_stop, &worker_stop);
                            }
                            "weixin" | "wechat" => {
                                match poll_weixin_ilink_once_with_vault(&store_c, vault_c.as_deref(), caller, route, &ws_root_c, &ch, &secret_val, wx_timeout_ms, extra_tools_c.as_ref()) {
                                    Ok((_, next_ms)) => wx_timeout_ms = next_ms,
                                    Err(err) if err.contains("-14") => {
                                        for _ in 0..60 {
                                            if is_im_stopped(&global_stop, &worker_stop) {
                                                break;
                                            }
                                            if resolve_channel_secret(&store_c, vault_c.as_ref(), &ch.id).as_deref() != Some(secret_val.as_str()) {
                                                break;
                                            }
                                            std::thread::sleep(Duration::from_secs(1));
                                        }
                                    }
                                    Err(_) => sleep_interruptible(3, &global_stop, &worker_stop),
                                }
                            }
                            _ => break,
                        }
                    }
                });
            if spawned.is_ok() {
                guard.insert(ch_id, ActiveChannelWorker { stop: ch_stop, finished: ch_finished, config_fingerprint });
            }
        }
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.active.lock() {
            guard.retain(|_, worker| {
                worker.stop.store(true, Ordering::Relaxed);
                !worker.finished.load(Ordering::Acquire)
            });
        }
    }
}

impl Default for ImGatewaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}
