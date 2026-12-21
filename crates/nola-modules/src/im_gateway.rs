// SPDX-License-Identifier: Apache-2.0
//! Native IM Gateway for Nola v2 (no public IP / webhook required):
//! - Access control & one-time pairing codes (`deny-by-default` DM guard)
//! - Telegram Bot API long-polling (`getUpdates`) with throttled streaming `editMessageText`
//! - Feishu / Lark official WebSocket long connection (`pbbp2.Frame` protobuf over RFC 6455 WS)
//!   with instant ACK, `tenant_access_token` caching, and CardKit v1 streaming cards
//! - Personal WeChat official Tencent iLink Bot API (QR code login, `getupdates` long-polling,
//!   persistent `context_token`, and `sendmessage`)

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use nola_engine::{AgentEngine, AgentEvent, AgentRunConfig, EffectivePolicy, ForceToolSet, ModelCaller};
use nola_store::{Store, Vault, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{SandboxMode, ToolContext};
use nola_types::{
    new_id, now_ms, FrozenSystemBlock, HostCapabilities, MediaAttachment, MessagingChannel,
    ModelRouteConfig,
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
const PAIRING_TTL_MS: i64 = 3_600_000; // 1 hour
const MAX_PENDING_PAIRINGS: usize = 32;
const STREAM_EDIT_INTERVAL_MS: u64 = 650;
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_FEISHU_FRAGMENTS: usize = 64;
const MAX_FEISHU_FRAG_ENTRIES: usize = 64;
const FEISHU_FRAG_TTL: Duration = Duration::from_secs(60);
const MAX_CONCURRENT_IM_TURNS: usize = 16;

static ACTIVE_IM_TURNS: AtomicUsize = AtomicUsize::new(0);

struct ImTurnGuard;

impl ImTurnGuard {
    fn try_acquire() -> Option<Self> {
        let mut cur = ACTIVE_IM_TURNS.load(Ordering::Acquire);
        loop {
            if cur >= MAX_CONCURRENT_IM_TURNS {
                return None;
            }
            match ACTIVE_IM_TURNS.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self),
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ImTurnGuard {
    fn drop(&mut self) {
        ACTIVE_IM_TURNS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let is_cgnat = a == 100 && (64..=127).contains(&b);
            let is_benchmark = a == 198 && (18..=19).contains(&b);
            !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_multicast()
                && !v4.is_documentation()
                && !is_cgnat
                && !is_benchmark
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && !is_ula
                && !is_link_local
        }
    }
}

fn validate_public_http_url(raw: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("unsupported url scheme".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("embedded credentials are not allowed".into());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "missing url host".to_string())?;
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns resolution failed: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("dns returned no addresses".into());
    }
    if addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err("url resolves to non-public ip".into());
    }
    Ok(parsed)
}

fn is_safe_path_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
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
    let key = format!("{IM_CONFIG_KV_PREFIX}{channel_id}");
    store
        .get_kv(&key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save_im_channel_config(
    store: &Store,
    channel_id: &str,
    cfg: &ImChannelConfig,
) -> Result<(), String> {
    let key = format!("{IM_CONFIG_KV_PREFIX}{channel_id}");
    let val = serde_json::to_value(cfg).map_err(|e| e.to_string())?;
    store.set_kv(&key, &val).map_err(|e| e.to_string())
}

fn load_pairing_codes(store: &Store, channel_id: &str) -> Vec<PairingCodeRecord> {
    let key = format!("{IM_PAIRING_KV_PREFIX}{channel_id}");
    let now = now_ms();
    store
        .get_kv(&key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<Vec<PairingCodeRecord>>(v).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.expires_at_ms > now)
        .collect()
}

fn save_pairing_codes(
    store: &Store,
    channel_id: &str,
    codes: &[PairingCodeRecord],
) -> Result<(), String> {
    let key = format!("{IM_PAIRING_KV_PREFIX}{channel_id}");
    let val = serde_json::to_value(codes).map_err(|e| e.to_string())?;
    store.set_kv(&key, &val).map_err(|e| e.to_string())
}

fn generate_pairing_code() -> String {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 4];
    let _ = rng.fill(&mut bytes);
    let n = u32::from_be_bytes(bytes) % 1_000_000;
    format!("{n:06}")
}

/// Evaluate whether `sender_id` is authorized to trigger an agent turn on `channel_id`.
/// Deny-by-default unless `open_dm == true` or `sender_id` is in `allowed_users`.
/// For unknown senders, issues (or reuses) a 6-digit pairing code valid for 1 hour.
pub fn evaluate_sender_access(
    store: &Store,
    channel_id: &str,
    sender_id: &str,
) -> ImAccessDecision {
    let cfg = load_im_channel_config(store, channel_id);
    if cfg.open_dm {
        return ImAccessDecision::Allowed;
    }
    let trimmed = sender_id.trim();
    if !trimmed.is_empty() && cfg.allowed_users.iter().any(|u| u.trim() == trimmed) {
        return ImAccessDecision::Allowed;
    }
    let mut codes = load_pairing_codes(store, channel_id);
    if let Some(existing) = codes.iter().find(|c| c.sender_id == trimmed) {
        return ImAccessDecision::PairingRequired {
            code: existing.code.clone(),
        };
    }
    let now = now_ms();
    let code = generate_pairing_code();
    if codes.len() >= MAX_PENDING_PAIRINGS {
        codes.remove(0);
    }
    codes.push(PairingCodeRecord {
        code: code.clone(),
        sender_id: trimmed.to_string(),
        created_at_ms: now,
        expires_at_ms: now + PAIRING_TTL_MS,
    });
    let _ = save_pairing_codes(store, channel_id, &codes);
    ImAccessDecision::PairingRequired { code }
}

pub fn list_pending_pairings(store: &Store, channel_id: &str) -> Vec<PairingCodeRecord> {
    load_pairing_codes(store, channel_id)
}

/// Approve either a pending 6-digit pairing code OR directly allow a `sender_id`.
pub fn approve_pairing_or_sender(
    store: &Store,
    channel_id: &str,
    code_or_sender: &str,
) -> Result<String, String> {
    let input = code_or_sender.trim();
    if input.is_empty() {
        return Err("pairing code or sender id must not be empty".into());
    }
    let mut codes = load_pairing_codes(store, channel_id);
    let sender = if let Some(pos) = codes.iter().position(|c| c.code == input) {
        let rec = codes.remove(pos);
        let _ = save_pairing_codes(store, channel_id, &codes);
        rec.sender_id
    } else {
        input.to_string()
    };
    let mut cfg = load_im_channel_config(store, channel_id);
    if !cfg.allowed_users.iter().any(|u| u.trim() == sender) {
        cfg.allowed_users.push(sender.clone());
        save_im_channel_config(store, channel_id, &cfg)?;
    }
    Ok(sender)
}

fn pairing_notice_text(channel_id: &str, sender_id: &str, code: &str) -> String {
    format!(
        "Access pending approval.\nPairing code: {code}\nSender ID: {sender_id}\n\nApprove on your Nola host:\n  nola channel approve {channel_id} {code}"
    )
}

fn sanitize_session_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".into()
    } else {
        cleaned.chars().take(64).collect()
    }
}

fn split_text_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= max_chars {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
        current.push(ch);
        count += 1;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImThreadBinding {
    pub session_id: String,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn binding_kv_key(channel_id: &str, thread_id: &str) -> String {
    format!(
        "{IM_BINDING_KV_PREFIX}{}:{}",
        sanitize_session_segment(channel_id),
        sanitize_session_segment(thread_id)
    )
}

fn default_channel_session_id(channel_id: &str, thread_id: &str) -> String {
    format!(
        "channel_{}_{}",
        sanitize_session_segment(channel_id),
        sanitize_session_segment(thread_id)
    )
}

pub fn resolve_im_thread_binding(
    store: &Store,
    channel_id: &str,
    thread_id: &str,
    default_workspace: &Path,
) -> (String, std::path::PathBuf) {
    let key = binding_kv_key(channel_id, thread_id);
    if let Ok(Some(val)) = store.get_kv(&key) {
        if let Ok(binding) = serde_json::from_value::<ImThreadBinding>(val) {
            let sid = if binding.session_id.trim().is_empty() {
                default_channel_session_id(channel_id, thread_id)
            } else {
                binding.session_id
            };
            let ws = binding
                .workspace_root
                .as_deref()
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| default_workspace.to_path_buf());
            return (sid, ws);
        }
    }
    (
        default_channel_session_id(channel_id, thread_id),
        default_workspace.to_path_buf(),
    )
}

fn save_im_thread_binding(
    store: &Store,
    channel_id: &str,
    thread_id: &str,
    binding: &ImThreadBinding,
) -> Result<(), String> {
    let key = binding_kv_key(channel_id, thread_id);
    let val = serde_json::to_value(binding).map_err(|e| e.to_string())?;
    store.set_kv(&key, &val).map_err(|e| e.to_string())
}

fn expand_tilde_path(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return std::path::PathBuf::from(home).join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return std::path::PathBuf::from(home);
        }
    }
    std::path::PathBuf::from(trimmed)
}

/// Handle built-in IM slash commands (`/new`, `/sessions`, `/use`, `/workspace`, `/status`, `/help`)
/// directly in the gateway without invoking an LLM turn.
pub fn try_handle_im_slash_command(
    store: &Store,
    channel: &MessagingChannel,
    thread_id: &str,
    default_workspace: &Path,
    text: &str,
) -> Option<String> {
    let trimmed = text.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next().unwrap_or("");
    // Strip optional Telegram bot mention suffix like `/new@MyBot`
    let cmd = raw_cmd.split('@').next().unwrap_or(raw_cmd).to_ascii_lowercase();
    let arg = parts.next().map(str::trim).unwrap_or("");

    let (cur_sid, cur_ws) = resolve_im_thread_binding(store, &channel.id, thread_id, default_workspace);

    match cmd.as_str() {
        "/help" => Some(
            "Nola IM Commands:\n\
             /new — Start a fresh session for this chat\n\
             /sessions — List recent Nola sessions\n\
             /use <id> — Bind this chat to an existing session (full ID or prefix)\n\
             /workspace <path> — Switch workspace directory for this chat\n\
             /status — Show current bound session & workspace"
                .to_string(),
        ),
        "/status" => Some(format!(
            "Channel: {} ({})\nSession: {}\nWorkspace: {}",
            channel.name,
            channel.kind,
            cur_sid,
            cur_ws.display()
        )),
        "/new" => {
            let short: String = new_id().chars().take(8).collect();
            let next_sid = format!(
                "{}_{}",
                default_channel_session_id(&channel.id, thread_id),
                short
            );
            let binding = ImThreadBinding {
                session_id: next_sid.clone(),
                workspace_root: Some(cur_ws.to_string_lossy().into_owned()),
                updated_at_ms: now_ms(),
            };
            match save_im_thread_binding(store, &channel.id, thread_id, &binding) {
                Ok(()) => Some(format!(
                    "Started new session: {next_sid}\nWorkspace: {}",
                    cur_ws.display()
                )),
                Err(e) => Some(format!("Failed to start new session: {e}")),
            }
        }
        "/sessions" => {
            let sessions = store.list_sessions(10).unwrap_or_default();
            if sessions.is_empty() {
                return Some("No saved sessions yet. Send a message or run /new.".into());
            }
            let mut lines = vec!["Recent sessions (use `/use <id>` to switch):".to_string()];
            for s in sessions {
                let marker = if s.id == cur_sid { "* " } else { "  " };
                let title = if s.title.trim().is_empty() {
                    "(untitled)"
                } else {
                    s.title.trim()
                };
                let short_id: String = s.id.chars().take(12).collect();
                lines.push(format!("{marker}{short_id} · {title}"));
            }
            Some(lines.join("\n"))
        }
        "/use" => {
            if arg.is_empty() {
                return Some("Usage: /use <session_id_or_prefix>".into());
            }
            let exact = store.get_session(arg).ok().flatten();
            let target = if let Some(s) = exact {
                Some(s)
            } else {
                let matches: Vec<_> = store
                    .list_sessions(50)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| s.id.starts_with(arg))
                    .collect();
                if matches.len() == 1 {
                    matches.into_iter().next()
                } else if matches.len() > 1 {
                    return Some(format!(
                        "Ambiguous prefix '{arg}' matched {} sessions. Please provide more characters.",
                        matches.len()
                    ));
                } else {
                    None
                }
            };
            let Some(sess) = target else {
                return Some(format!("Session '{arg}' not found. Run /sessions to list available sessions."));
            };
            let next_ws = if !sess.workspace_root.trim().is_empty()
                && Path::new(&sess.workspace_root).is_dir()
            {
                sess.workspace_root.clone()
            } else {
                cur_ws.to_string_lossy().into_owned()
            };
            let binding = ImThreadBinding {
                session_id: sess.id.clone(),
                workspace_root: Some(next_ws.clone()),
                updated_at_ms: now_ms(),
            };
            match save_im_thread_binding(store, &channel.id, thread_id, &binding) {
                Ok(()) => Some(format!(
                    "Switched to session: {} ({})\nWorkspace: {}",
                    sess.id,
                    if sess.title.trim().is_empty() { "(untitled)" } else { sess.title.trim() },
                    next_ws
                )),
                Err(e) => Some(format!("Failed to switch session: {e}")),
            }
        }
        "/workspace" => {
            if arg.is_empty() {
                return Some(format!(
                    "Current workspace: {}\nUsage: /workspace <directory_path>",
                    cur_ws.display()
                ));
            }
            let path = expand_tilde_path(arg);
            if !path.is_dir() {
                return Some(format!("Directory does not exist: {}", path.display()));
            }
            let canon = std::fs::canonicalize(&path).unwrap_or(path);
            let binding = ImThreadBinding {
                session_id: cur_sid,
                workspace_root: Some(canon.to_string_lossy().into_owned()),
                updated_at_ms: now_ms(),
            };
            match save_im_thread_binding(store, &channel.id, thread_id, &binding) {
                Ok(()) => Some(format!("Switched workspace to: {}", canon.display())),
                Err(e) => Some(format!("Failed to switch workspace: {e}")),
            }
        }
        _ => None,
    }
}

const MAX_INBOUND_IMAGE_BYTES: usize = 10 * 1024 * 1024;

fn sniff_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

pub fn build_image_media_attachment(bytes: &[u8], filename: &str) -> Option<MediaAttachment> {
    if bytes.is_empty() || bytes.len() > MAX_INBOUND_IMAGE_BYTES {
        return None;
    }
    let mime_type = sniff_image_mime(bytes).to_string();
    let sha256 = hex::encode(Sha256::digest(bytes));
    Some(MediaAttachment {
        mime_type,
        filename: filename.to_string(),
        bytes_base64: BASE64.encode(bytes),
        sha256,
        raw_bytes_len: bytes.len(),
    })
}

/// Shared AgentEngine turn executor for native IM gateways with streaming callback support.
pub fn run_im_agent_turn<F>(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    on_delta: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    run_im_agent_turn_with_media(
        store,
        caller,
        route,
        workspace_root,
        channel,
        thread_id,
        sender_id,
        text,
        Vec::new(),
        on_delta,
    )
}

/// Shared AgentEngine turn executor supporting multimodal image attachments (`MediaAttachment`).
pub fn run_im_agent_turn_with_media<F>(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel: &MessagingChannel,
    thread_id: &str,
    sender_id: &str,
    text: &str,
    media: Vec<MediaAttachment>,
    mut on_delta: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    if media.is_empty() {
        if let Some(cmd_reply) =
            try_handle_im_slash_command(store, channel, thread_id, workspace_root, text)
        {
            return Ok(cmd_reply);
        }
    }
    let effective_text = if text.trim().is_empty() && !media.is_empty() {
        "Please analyze the attached image."
    } else {
        text
    };

    let (session_id, effective_workspace) =
        resolve_im_thread_binding(store, &channel.id, thread_id, workspace_root);
    let _ = store.append_event(
        &session_id,
        "messaging_inbound",
        json!({
            "channel_id": channel.id,
            "channel_kind": channel.kind,
            "chat_id": thread_id,
            "sender": sender_id,
            "text": effective_text,
            "media_count": media.len(),
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );

    let user_home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let suite = Arc::new(crate::ModulesSuite::new(
        store.clone(),
        effective_workspace.clone(),
        user_home.clone(),
    ));
    let registry = suite.tool_registry();
    let engine = AgentEngine::new(store.clone(), Arc::new(registry), caller);

    let policy = EffectivePolicy::load(
        &effective_workspace,
        user_home.as_deref(),
        false,
        Some(nola_types::PermissionProfile::Cautious),
        true,
    );
    let mut ctx = ToolContext::new(&effective_workspace).with_session_id(&session_id);
    ctx.permission_profile = policy.profile;
    ctx.network_allowed = policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();

    let hooks = crate::local_models_plugins::load_configured_hooks(
        store,
        &effective_workspace,
        user_home.as_deref(),
        policy.workspace_trusted,
    );
    let run_cfg = AgentRunConfig {
        session_id: Some(session_id.clone()),
        resume: true,
        route,
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "messaging_channel".into(),
            text: format!(
                "You are Nola, a concise local-first AI assistant replying via messaging channel '{}' ({}). Keep answers clear and well-structured for chat.",
                channel.name, channel.kind
            ),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: policy.network_allowed,
        },
        policy,
        hooks,
        approval: None,
        max_steps: 16,
        force_tool_set: ForceToolSet::Auto,
        stream: true,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: true,
        inbox: None,
    };

    let mut accumulated = String::new();
    let res = engine
        .run_with_media(&ctx, effective_text, media, run_cfg, |ev| match ev {
            AgentEvent::TextDelta { delta } => {
                accumulated.push_str(&delta);
                on_delta(&accumulated);
            }
            AgentEvent::StreamReset => {
                accumulated.clear();
            }
            _ => {}
        })
        .map_err(|e| e.to_string())?;

    let final_text = if !res.final_text.trim().is_empty() {
        res.final_text
    } else if !accumulated.trim().is_empty() {
        accumulated
    } else {
        "(empty response)".to_string()
    };

    let _ = store.append_event(
        &session_id,
        "messaging_outbound",
        json!({
            "channel_id": channel.id,
            "channel_kind": channel.kind,
            "chat_id": thread_id,
            "reply": final_text,
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(final_text)
}

// ============================================================================
// 2. Telegram Long-Polling + Throttled Streaming Message Edit
// ============================================================================

fn telegram_send_message(
    client: &reqwest::blocking::Client,
    api_base: &str,
    bot_token: &str,
    chat_id: &str,
    text: &str,
) -> Result<Option<i64>, String> {
    let url = format!("{}/bot{bot_token}/sendMessage", api_base.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&json!({ "chat_id": chat_id, "text": text }))
        .send()
        .map_err(|e| format!("telegram sendMessage failed: {e}"))?;
    let status = resp.status();
    let body: Value = resp.json().unwrap_or_default();
    if !status.is_success() || body.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(format!("telegram sendMessage HTTP {status}: {body}"));
    }
    Ok(body.pointer("/result/message_id").and_then(Value::as_i64))
}

fn telegram_edit_message(
    client: &reqwest::blocking::Client,
    api_base: &str,
    bot_token: &str,
    chat_id: &str,
    message_id: i64,
    text: &str,
) -> Result<(), String> {
    let url = format!(
        "{}/bot{bot_token}/editMessageText",
        api_base.trim_end_matches('/')
    );
    let resp = client
        .post(&url)
        .json(&json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": text,
        }))
        .send()
        .map_err(|e| format!("telegram editMessageText failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("telegram editMessageText HTTP {status}"));
    }
    Ok(())
}

fn telegram_download_image(
    client: &reqwest::blocking::Client,
    api_base: &str,
    bot_token: &str,
    file_id: &str,
) -> Option<MediaAttachment> {
    let base = api_base.trim_end_matches('/');
    let info_url = format!(
        "{base}/bot{bot_token}/getFile?file_id={}",
        url::form_urlencoded::byte_serialize(file_id.as_bytes()).collect::<String>()
    );
    let info_resp = client.get(&info_url).send().ok()?;
    if !info_resp.status().is_success() {
        return None;
    }
    let info_json: Value = info_resp.json().ok()?;
    let file_path = info_json.pointer("/result/file_path")?.as_str()?;
    let file_url = format!("{base}/file/bot{bot_token}/{file_path}");
    let mut file_resp = client.get(&file_url).send().ok()?;
    if !file_resp.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    file_resp
        .by_ref()
        .take((MAX_INBOUND_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    let filename = file_path.rsplit('/').next().unwrap_or("telegram-image.jpg");
    build_image_media_attachment(&bytes, filename)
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
    let cfg = load_im_channel_config(store, &channel.id);
    let api_base = cfg
        .telegram_api_base
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_TELEGRAM_API_BASE);
    let offset_key = format!("telegram_offset:{}", channel.id);
    let next_offset = store
        .get_kv(&offset_key)
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(long_poll_timeout_secs + 10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let poll_url = format!(
        "{}/bot{bot_token}/getUpdates?offset={next_offset}&timeout={long_poll_timeout_secs}&limit=10",
        api_base.trim_end_matches('/')
    );
    let resp = client
        .get(&poll_url)
        .send()
        .map_err(|e| format!("telegram getUpdates failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("telegram getUpdates HTTP {}", resp.status()));
    }
    let body: Value = resp.json().map_err(|e| e.to_string())?;
    let updates = body
        .get("result")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut max_id = next_offset;
    let mut processed = 0usize;
    for upd in updates {
        let uid = upd.get("update_id").and_then(Value::as_i64);
        let text = upd
            .pointer("/message/text")
            .or_else(|| upd.pointer("/message/caption"))
            .or_else(|| upd.pointer("/text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let photo_file_id = upd
            .pointer("/message/photo")
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|p| p.get("file_id"))
            .and_then(Value::as_str)
            .or_else(|| {
                let is_img_doc = upd
                    .pointer("/message/document/mime_type")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("image/"));
                if is_img_doc {
                    upd.pointer("/message/document/file_id").and_then(Value::as_str)
                } else {
                    None
                }
            });
        let chat_id = upd
            .pointer("/message/chat/id")
            .or_else(|| upd.pointer("/chat_id"))
            .and_then(|v| {
                v.as_i64()
                    .map(|n| n.to_string())
                    .or_else(|| v.as_str().map(ToString::to_string))
            })
            .unwrap_or_default();
        let sender_id = upd
            .pointer("/message/from/id")
            .and_then(|v| {
                v.as_i64()
                    .map(|n| n.to_string())
                    .or_else(|| v.as_str().map(ToString::to_string))
            })
            .or_else(|| {
                upd.pointer("/message/from/username")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| chat_id.clone());

        if (text.is_empty() && photo_file_id.is_none()) || chat_id.is_empty() {
            if let Some(id) = uid {
                max_id = max_id.max(id + 1);
            }
            continue;
        }

        match evaluate_sender_access(store, &channel.id, &sender_id) {
            ImAccessDecision::PairingRequired { code } => {
                let notice = pairing_notice_text(&channel.id, &sender_id, &code);
                let _ = telegram_send_message(&client, api_base, bot_token, &chat_id, &notice);
                if let Some(id) = uid {
                    max_id = max_id.max(id + 1);
                }
                processed += 1;
                continue;
            }
            ImAccessDecision::Allowed => {}
        }

        let mut media = Vec::new();
        if let Some(fid) = photo_file_id {
            if let Some(att) = telegram_download_image(&client, api_base, bot_token, fid) {
                media.push(att);
            }
        }

        let placeholder_id = telegram_send_message(&client, api_base, bot_token, &chat_id, "⏳ ...")
            .ok()
            .flatten();
        let mut last_edit = Instant::now();
        let mut last_sent_text = String::new();

        let reply_res = run_im_agent_turn_with_media(
            store,
            Arc::clone(&caller),
            route.clone(),
            workspace_root,
            channel,
            &chat_id,
            &sender_id,
            text,
            media,
            |acc| {
                if let Some(mid) = placeholder_id {
                    if !acc.trim().is_empty()
                        && acc != last_sent_text
                        && last_edit.elapsed() >= Duration::from_millis(STREAM_EDIT_INTERVAL_MS)
                    {
                        let preview: String = acc.chars().take(3900).collect();
                        if telegram_edit_message(
                            &client, api_base, bot_token, &chat_id, mid, &preview,
                        )
                        .is_ok()
                        {
                            last_sent_text = preview;
                            last_edit = Instant::now();
                        }
                    }
                }
            },
        );

        let final_text = match reply_res {
            Ok(t) => t,
            Err(err) => format!("Error: {err}"),
        };
        let chunks = split_text_chunks(&final_text, 4000);
        for (idx, chunk) in chunks.iter().enumerate() {
            if idx == 0 {
                if let Some(mid) = placeholder_id {
                    if *chunk != last_sent_text
                        && telegram_edit_message(&client, api_base, bot_token, &chat_id, mid, chunk)
                            .is_err()
                    {
                        let _ =
                            telegram_send_message(&client, api_base, bot_token, &chat_id, chunk);
                    }
                } else {
                    let _ = telegram_send_message(&client, api_base, bot_token, &chat_id, chunk);
                }
            } else {
                let _ = telegram_send_message(&client, api_base, bot_token, &chat_id, chunk);
            }
        }
        if let Some(id) = uid {
            max_id = max_id.max(id + 1);
        }
        processed += 1;
    }

    if max_id > next_offset {
        let _ = store.set_kv(&offset_key, &json!(max_id));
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
        let host = parsed
            .host_str()
            .ok_or_else(|| "ws url missing host".to_string())?;
        let port = parsed.port().unwrap_or(if use_tls { 443 } else { 80 });
        let addr = format!("{host}:{port}")
            .to_socket_addrs()
            .map_err(|e| format!("dns resolve failed: {e}"))?
            .next()
            .ok_or_else(|| "no socket address resolved".to_string())?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
            .map_err(|e| format!("tcp connect failed: {e}"))?;
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));

        let mut stream = if use_tls {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                let connector =
                    native_tls::TlsConnector::new().map_err(|e| format!("tls init failed: {e}"))?;
                let tls = connector
                    .connect(host, tcp)
                    .map_err(|e| format!("tls handshake failed: {e}"))?;
                WsTransport::NativeTls(Box::new(tls))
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
                let conn = rustls::ClientConnection::new(Arc::new(cfg), server_name)
                    .map_err(|e| format!("rustls init failed: {e}"))?;
                WsTransport::Rustls(Box::new(rustls::StreamOwned::new(conn, tcp)))
            }
        } else {
            WsTransport::Plain(tcp)
        };

        let rng = SystemRandom::new();
        let mut key_bytes = [0u8; 16];
        let _ = rng.fill(&mut key_bytes);
        let ws_key = BASE64.encode(key_bytes);

        let mut path_q = parsed.path().to_string();
        if path_q.is_empty() {
            path_q.push('/');
        }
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
        let expected_accept = BASE64.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        let accept_ok = header_str.lines().any(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                k.eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept
            })
        });
        if !accept_ok {
            return Err("ws Sec-WebSocket-Accept mismatch".into());
        }
        Ok(Self { stream })
    }

    fn set_read_timeout(&self, dur: Option<Duration>) {
        let _ = self.stream.set_read_timeout(dur);
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let rng = SystemRandom::new();
        let mut mask = [0u8; 4];
        let _ = rng.fill(&mut mask);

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
        self.stream
            .write_all(&frame)
            .and_then(|_| self.stream.flush())
            .map_err(|e| format!("ws send failed: {e}"))
    }

    fn send_binary(&mut self, data: &[u8]) -> Result<(), String> {
        self.send_frame(0x2, data)
    }

    fn send_pong(&mut self, data: &[u8]) -> Result<(), String> {
        self.send_frame(0xA, data)
    }

    /// Returns `Ok(None)` on read timeout (so the caller can check shutdown / send ping).
    fn read_message(&mut self) -> Result<Option<WsMessage>, String> {
        let mut assembled = Vec::new();
        let mut first_opcode: Option<u8> = None;

        loop {
            let mut hdr = [0u8; 2];
            match self.stream.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && first_opcode.is_none() =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(format!("ws read header failed: {e}")),
            }
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7F) as u64;
            if len == 126 {
                let mut ext = [0u8; 2];
                self.stream
                    .read_exact(&mut ext)
                    .map_err(|e| format!("ws read len16 failed: {e}"))?;
                len = u16::from_be_bytes(ext) as u64;
            } else if len == 127 {
                let mut ext = [0u8; 8];
                self.stream
                    .read_exact(&mut ext)
                    .map_err(|e| format!("ws read len64 failed: {e}"))?;
                len = u64::from_be_bytes(ext);
            }
            if len > 16 * 1024 * 1024 {
                return Err(format!("ws frame too large: {len} bytes"));
            }
            let mut mask = [0u8; 4];
            if masked {
                self.stream
                    .read_exact(&mut mask)
                    .map_err(|e| format!("ws read mask failed: {e}"))?;
            }
            let mut payload = vec![0u8; len as usize];
            if len > 0 {
                self.stream
                    .read_exact(&mut payload)
                    .map_err(|e| format!("ws read payload failed: {e}"))?;
                if masked {
                    for (i, b) in payload.iter_mut().enumerate() {
                        *b ^= mask[i % 4];
                    }
                }
            }
            match opcode {
                0x8 => return Ok(Some(WsMessage::Close)),
                0x9 => return Ok(Some(WsMessage::Ping(payload))),
                0xA => return Ok(Some(WsMessage::Pong(payload))),
                0x1 | 0x2 => {
                    if assembled.len().saturating_add(payload.len()) > MAX_WS_MESSAGE_BYTES {
                        return Err(format!(
                            "ws assembled message too large: {} bytes",
                            assembled.len().saturating_add(payload.len())
                        ));
                    }
                    first_opcode = Some(opcode);
                    assembled.extend_from_slice(&payload);
                    if fin {
                        break;
                    }
                }
                0x0 => {
                    if assembled.len().saturating_add(payload.len()) > MAX_WS_MESSAGE_BYTES {
                        return Err(format!(
                            "ws assembled message too large: {} bytes",
                            assembled.len().saturating_add(payload.len())
                        ));
                    }
                    assembled.extend_from_slice(&payload);
                    if fin {
                        break;
                    }
                }
                _ => {
                    if fin {
                        return Ok(None);
                    }
                }
            }
        }
        match first_opcode {
            Some(0x1) => Ok(Some(WsMessage::Text(
                String::from_utf8_lossy(&assembled).into_owned(),
            ))),
            _ => Ok(Some(WsMessage::Binary(assembled))),
        }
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
        self.headers
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.seq_id != 0 {
            pb_write_varint_field(&mut out, 1, self.seq_id);
        }
        if self.log_id != 0 {
            pb_write_varint_field(&mut out, 2, self.log_id);
        }
        if self.service != 0 {
            pb_write_varint_field(&mut out, 3, self.service as i64 as u64);
        }
        if self.method != 0 {
            pb_write_varint_field(&mut out, 4, self.method as i64 as u64);
        }
        for (k, v) in &self.headers {
            let mut hbuf = Vec::new();
            if !k.is_empty() {
                pb_write_bytes_field(&mut hbuf, 1, k.as_bytes());
            }
            if !v.is_empty() {
                pb_write_bytes_field(&mut hbuf, 2, v.as_bytes());
            }
            pb_write_bytes_field(&mut out, 5, &hbuf);
        }
        if let Some(ref enc) = self.payload_encoding {
            pb_write_bytes_field(&mut out, 6, enc.as_bytes());
        }
        if let Some(ref pt) = self.payload_type {
            pb_write_bytes_field(&mut out, 7, pt.as_bytes());
        }
        if let Some(ref payload) = self.payload {
            pb_write_bytes_field(&mut out, 8, payload);
        }
        if let Some(ref lid) = self.log_id_new {
            pb_write_bytes_field(&mut out, 9, lid.as_bytes());
        }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, String> {
        let mut frame = Self::default();
        let mut pos = 0usize;
        while pos < data.len() {
            let tag = pb_read_varint(data, &mut pos)?;
            let field = tag >> 3;
            let wire = tag & 0x07;
            match (field, wire) {
                (1, 0) => frame.seq_id = pb_read_varint(data, &mut pos)?,
                (2, 0) => frame.log_id = pb_read_varint(data, &mut pos)?,
                (3, 0) => frame.service = pb_read_varint(data, &mut pos)? as i32,
                (4, 0) => frame.method = pb_read_varint(data, &mut pos)? as i32,
                (5, 2) => {
                    let hbytes = pb_read_bytes(data, &mut pos)?;
                    let mut hpos = 0usize;
                    let (mut k, mut v) = (String::new(), String::new());
                    while hpos < hbytes.len() {
                        let htag = pb_read_varint(hbytes, &mut hpos)?;
                        match (htag >> 3, htag & 0x07) {
                            (1, 2) => {
                                k = String::from_utf8_lossy(pb_read_bytes(hbytes, &mut hpos)?)
                                    .into_owned();
                            }
                            (2, 2) => {
                                v = String::from_utf8_lossy(pb_read_bytes(hbytes, &mut hpos)?)
                                    .into_owned();
                            }
                            (_, w) => pb_skip_field(hbytes, &mut hpos, w)?,
                        }
                    }
                    frame.headers.push((k, v));
                }
                (6, 2) => {
                    frame.payload_encoding =
                        Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned());
                }
                (7, 2) => {
                    frame.payload_type =
                        Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned());
                }
                (8, 2) => {
                    frame.payload = Some(pb_read_bytes(data, &mut pos)?.to_vec());
                }
                (9, 2) => {
                    frame.log_id_new =
                        Some(String::from_utf8_lossy(pb_read_bytes(data, &mut pos)?).into_owned());
                }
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
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn pb_write_varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    pb_write_varint(out, ((field as u64) << 3) | 0);
    pb_write_varint(out, v);
}

fn pb_write_bytes_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    pb_write_varint(out, ((field as u64) << 3) | 2);
    pb_write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn pb_read_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < data.len() {
        let b = data[*pos];
        *pos += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err("protobuf varint overflow".into());
        }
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
        0 => {
            let _ = pb_read_varint(data, pos)?;
            Ok(())
        }
        1 => {
            if *pos + 8 > data.len() {
                return Err("protobuf EOF skipping fixed64".into());
            }
            *pos += 8;
            Ok(())
        }
        2 => {
            let _ = pb_read_bytes(data, pos)?;
            Ok(())
        }
        5 => {
            if *pos + 4 > data.len() {
                return Err("protobuf EOF skipping fixed32".into());
            }
            *pos += 4;
            Ok(())
        }
        _ => Err(format!("unsupported protobuf wire type {wire}")),
    }
}

fn feishu_tenant_token_cache() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn feishu_fetch_tenant_token_with_expiry(
    client: &reqwest::blocking::Client,
    domain: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, u64), String> {
    let url = format!(
        "{}/open-apis/auth/v3/tenant_access_token/internal",
        domain.trim_end_matches('/')
    );
    let resp = client
        .post(&url)
        .json(&json!({ "app_id": app_id, "app_secret": app_secret }))
        .send()
        .map_err(|e| format!("feishu tenant token request failed: {e}"))?;
    let body: Value = resp.json().map_err(|e| e.to_string())?;
    if body.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err(format!("feishu tenant token error: {body}"));
    }
    let token = body
        .get("tenant_access_token")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| "feishu response missing tenant_access_token".to_string())?;
    let expire = body.get("expire").and_then(Value::as_u64).unwrap_or(7200);
    Ok((token, expire))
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
    let (token, expire_secs) =
        feishu_fetch_tenant_token_with_expiry(client, domain, app_id, app_secret)?;
    let ttl_secs = expire_secs.saturating_sub(120).max(30);
    if let Ok(mut guard) = feishu_tenant_token_cache().lock() {
        guard.insert(
            cache_key,
            (token.clone(), Instant::now() + Duration::from_secs(ttl_secs)),
        );
    }
    Ok(token)
}

fn feishu_send_text_message(
    client: &reqwest::blocking::Client,
    domain: &str,
    tenant_token: &str,
    chat_id: &str,
    text: &str,
) -> Result<(), String> {
    let url = format!(
        "{}/open-apis/im/v1/messages?receive_id_type=chat_id",
        domain.trim_end_matches('/')
    );
    let content = json!({ "text": text }).to_string();
    let resp = client
        .post(&url)
        .bearer_auth(tenant_token)
        .json(&json!({
            "receive_id": chat_id,
            "msg_type": "text",
            "content": content,
        }))
        .send()
        .map_err(|e| format!("feishu send message failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("feishu send message HTTP {}", resp.status()));
    }
    Ok(())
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
            "body": {
                "elements": [{
                    "tag": "markdown",
                    "element_id": "markdown_1",
                    "content": "⏳ ..."
                }]
            }
        });
        let create_url = format!("{}/open-apis/cardkit/v1/cards", domain.trim_end_matches('/'));
        let resp = client
            .post(&create_url)
            .bearer_auth(tenant_token)
            .json(&json!({ "type": "card_json", "data": card_json.to_string() }))
            .send()
            .ok()?;
        let body: Value = resp.json().ok()?;
        if body.get("code").and_then(Value::as_i64) != Some(0) {
            return None;
        }
        let card_id = body.pointer("/data/card_id")?.as_str()?.to_string();

        let msg_url = format!(
            "{}/open-apis/im/v1/messages?receive_id_type=chat_id",
            domain.trim_end_matches('/')
        );
        let msg_content = json!({ "type": "card", "data": { "card_id": card_id } }).to_string();
        let send_resp = client
            .post(&msg_url)
            .bearer_auth(tenant_token)
            .json(&json!({
                "receive_id": chat_id,
                "msg_type": "interactive",
                "content": msg_content,
            }))
            .send()
            .ok()?;
        if !send_resp.status().is_success() {
            return None;
        }
        Some(Self {
            client,
            domain,
            tenant_token,
            card_id,
            sequence: 1,
        })
    }

    fn update_content(&mut self, full_text: &str) {
        self.sequence += 1;
        let url = format!(
            "{}/open-apis/cardkit/v1/cards/{}/elements/markdown_1/content",
            self.domain.trim_end_matches('/'),
            self.card_id
        );
        let _ = self
            .client
            .put(&url)
            .bearer_auth(self.tenant_token)
            .json(&json!({
                "content": full_text,
                "sequence": self.sequence,
            }))
            .send();
    }

    fn finish(&mut self, final_text: &str) {
        self.update_content(final_text);
        self.sequence += 1;
        let url = format!(
            "{}/open-apis/cardkit/v1/cards/{}/settings",
            self.domain.trim_end_matches('/'),
            self.card_id
        );
        let _ = self
            .client
            .patch(&url)
            .bearer_auth(self.tenant_token)
            .json(&json!({
                "settings": json!({ "config": { "streaming_mode": false } }).to_string(),
                "sequence": self.sequence,
            }))
            .send();
    }
}

fn feishu_request_ws_endpoint(
    client: &reqwest::blocking::Client,
    domain: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, u64), String> {
    let url = format!("{}/callback/ws/endpoint", domain.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&json!({ "AppID": app_id, "AppSecret": app_secret }))
        .send()
        .map_err(|e| format!("feishu ws endpoint request failed: {e}"))?;
    let body: Value = resp.json().map_err(|e| e.to_string())?;
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        return Err(format!("feishu ws endpoint error code={code}: {body}"));
    }
    let ws_url = body
        .pointer("/data/URL")
        .or_else(|| body.pointer("/data/url"))
        .and_then(Value::as_str)
        .ok_or_else(|| "feishu ws endpoint missing data.URL".to_string())?
        .to_string();
    let ping_interval = body
        .pointer("/data/ClientConfig/PingInterval")
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .max(10);
    Ok((ws_url, ping_interval))
}

/// Run one Feishu / Lark official WebSocket long-connection session until disconnected or
/// `shutdown` is set. Immediately ACKs every DATA frame (`{"code":200}`) before dispatching
/// `im.message.receive_v1` turns with CardKit streaming (falling back to plain text).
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
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let (ws_url, mut ping_interval_secs) =
        feishu_request_ws_endpoint(&client, domain, app_id, app_secret)?;
    let service_id: i32 = Url::parse(&ws_url)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "service_id")
                .and_then(|(_, v)| v.parse::<i32>().ok())
        })
        .unwrap_or(0);

    let mut ws = SyncWsClient::connect(&ws_url)?;
    ws.set_read_timeout(Some(Duration::from_secs(2)));

    let mut seq_counter = 1u64;
    let send_ping = |ws: &mut SyncWsClient, seq: &mut u64| -> Result<(), String> {
        let ping = FeishuPbFrame {
            seq_id: *seq,
            log_id: 0,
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

    while !shutdown.load(Ordering::Relaxed) {
        if last_ping.elapsed() >= Duration::from_secs(ping_interval_secs) {
            send_ping(&mut ws, &mut seq_counter)?;
            last_ping = Instant::now();
        }
        match ws.read_message()? {
            None => continue,
            Some(WsMessage::Close) => break,
            Some(WsMessage::Ping(p)) => {
                let _ = ws.send_pong(&p);
            }
            Some(WsMessage::Pong(_)) | Some(WsMessage::Text(_)) => {}
            Some(WsMessage::Binary(raw)) => {
                let Ok(frame) = FeishuPbFrame::decode(&raw) else {
                    continue;
                };
                if frame.method == FEISHU_FRAME_CONTROL {
                    if frame.header("type") == Some("pong") {
                        if let Some(payload) = frame.payload.as_deref() {
                            if let Ok(cfg_json) = serde_json::from_slice::<Value>(payload) {
                                if let Some(pi) =
                                    cfg_json.get("PingInterval").and_then(Value::as_u64)
                                {
                                    ping_interval_secs = pi.max(10);
                                }
                            }
                        }
                    }
                    continue;
                }
                if frame.method != FEISHU_FRAME_DATA {
                    continue;
                }

                // Always ACK immediately within Feishu's 3-second deadline.
                let mut ack = frame.clone();
                ack.payload = Some(br#"{"code":200,"headers":{},"data":[]}"#.to_vec());
                ack.headers.push(("biz_rt".into(), "0".into()));
                let _ = ws.send_binary(&ack.encode());

                let payload_bytes = match frame.payload.as_ref() {
                    Some(bytes) => {
                        let bytes = bytes.clone();
                        let sum = frame
                            .header("sum")
                            .and_then(|s| s.parse::<usize>().ok())
                            .unwrap_or(1);
                        let seq = frame
                            .header("seq")
                            .and_then(|s| s.parse::<usize>().ok())
                            .unwrap_or(0);
                        if sum == 0 || sum > MAX_FEISHU_FRAGMENTS || seq >= sum {
                            continue;
                        }
                        if sum > 1 {
                            frag_buf.retain(|_, (ts, _, _)| ts.elapsed() < FEISHU_FRAG_TTL);
                            let mid = frame
                                .header("message_id")
                                .unwrap_or("frag")
                                .to_string();
                            if !frag_buf.contains_key(&mid)
                                && frag_buf.len() >= MAX_FEISHU_FRAG_ENTRIES
                            {
                                if let Some(oldest_key) = frag_buf
                                    .iter()
                                    .min_by_key(|(_, (ts, _, _))| *ts)
                                    .map(|(k, _)| k.clone())
                                {
                                    frag_buf.remove(&oldest_key);
                                }
                            }
                            let mut oversized = false;
                            let complete = {
                                let (_, total_bytes, slots) = frag_buf
                                    .entry(mid.clone())
                                    .or_insert_with(|| (Instant::now(), 0, vec![None; sum]));
                                if seq < slots.len() {
                                    let prev_len = slots[seq].as_ref().map_or(0, Vec::len);
                                    let next_total = total_bytes
                                        .saturating_sub(prev_len)
                                        .saturating_add(bytes.len());
                                    if next_total > MAX_WS_MESSAGE_BYTES {
                                        oversized = true;
                                    } else {
                                        *total_bytes = next_total;
                                        slots[seq] = Some(bytes);
                                    }
                                }
                                !oversized && slots.iter().all(Option::is_some)
                            };
                            if oversized {
                                frag_buf.remove(&mid);
                                continue;
                            }
                            if complete {
                                let parts = frag_buf
                                    .remove(&mid)
                                    .map(|(_, _, slots)| slots)
                                    .unwrap_or_default();
                                let mut combined = Vec::new();
                                for p in parts.into_iter().flatten() {
                                    if combined.len().saturating_add(p.len())
                                        > MAX_WS_MESSAGE_BYTES
                                    {
                                        combined.clear();
                                        break;
                                    }
                                    combined.extend_from_slice(&p);
                                }
                                if combined.is_empty() {
                                    continue;
                                }
                                combined
                            } else {
                                continue;
                            }
                        } else {
                            if bytes.len() > MAX_WS_MESSAGE_BYTES {
                                continue;
                            }
                            bytes
                        }
                    }
                    None => continue,
                };

                let Ok(event_json) = serde_json::from_slice::<Value>(&payload_bytes) else {
                    continue;
                };
                let event_type = event_json
                    .pointer("/header/event_type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if event_type != "im.message.receive_v1" {
                    continue;
                }
                let chat_id = event_json
                    .pointer("/event/message/chat_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let message_id = event_json
                    .pointer("/event/message/message_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let msg_type = event_json
                    .pointer("/event/message/message_type")
                    .and_then(Value::as_str)
                    .unwrap_or("text")
                    .to_string();
                let sender_id = event_json
                    .pointer("/event/sender/sender_id/open_id")
                    .or_else(|| event_json.pointer("/event/sender/sender_id/user_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let content_raw = event_json
                    .pointer("/event/message/content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let parsed_content = serde_json::from_str::<Value>(content_raw).ok();
                let image_key = if msg_type == "image" {
                    parsed_content
                        .as_ref()
                        .and_then(|v| v.get("image_key").and_then(Value::as_str))
                        .map(ToString::to_string)
                } else {
                    None
                };
                let text = if msg_type == "image" {
                    String::new()
                } else {
                    parsed_content
                        .as_ref()
                        .and_then(|v| v.get("text").and_then(Value::as_str).map(ToString::to_string))
                        .unwrap_or_else(|| content_raw.to_string())
                        .trim()
                        .to_string()
                };
                if chat_id.is_empty() || (text.is_empty() && image_key.is_none()) {
                    continue;
                }

                // Evaluate sender access before spawning a worker thread.
                match evaluate_sender_access(store, &channel.id, &sender_id) {
                    ImAccessDecision::PairingRequired { code } => {
                        if let Ok(token) = feishu_get_cached_tenant_token(
                            &client,
                            &channel.id,
                            domain,
                            app_id,
                            app_secret,
                        ) {
                            let notice = pairing_notice_text(&channel.id, &sender_id, &code);
                            let _ = feishu_send_text_message(
                                &client, domain, &token, &chat_id, &notice,
                            );
                        }
                        continue;
                    }
                    ImAccessDecision::Allowed => {}
                }

                // Bound concurrent inbound turn worker threads.
                let Some(turn_guard) = ImTurnGuard::try_acquire() else {
                    continue;
                };

                // Dispatch turn on a worker thread so WS pings/ACKs stay responsive.
                let store_c = store.clone();
                let caller_c = Arc::clone(&caller);
                let route_c = route.clone();
                let ws_root_c = workspace_root.to_path_buf();
                let ch_c = channel.clone();
                let domain_c = domain.to_string();
                let app_id_c = app_id.to_string();
                let app_secret_c = app_secret.to_string();
                let _ = std::thread::Builder::new()
                    .name("nola-feishu-turn".into())
                    .spawn(move || {
                        let _guard = turn_guard;
                        let http = match reqwest::blocking::Client::builder()
                            .timeout(Duration::from_secs(20))
                            .redirect(reqwest::redirect::Policy::none())
                            .build()
                        {
                            Ok(c) => c,
                            Err(_) => return,
                        };
                        let Ok(token) = feishu_get_cached_tenant_token(
                            &http,
                            &ch_c.id,
                            &domain_c,
                            &app_id_c,
                            &app_secret_c,
                        ) else {
                            return;
                        };
                        let mut media = Vec::new();
                        if let Some(ref ikey) = image_key {
                            if is_safe_path_segment(&message_id) && is_safe_path_segment(ikey) {
                                let res_url = format!(
                                    "{}/open-apis/im/v1/messages/{}/resources/{}?type=image",
                                    domain_c.trim_end_matches('/'),
                                    message_id,
                                    ikey
                                );
                                if let Ok(mut resp) = http.get(&res_url).bearer_auth(&token).send() {
                                    if resp.status().is_success() {
                                        let mut bytes = Vec::new();
                                        if resp
                                            .by_ref()
                                            .take((MAX_INBOUND_IMAGE_BYTES + 1) as u64)
                                            .read_to_end(&mut bytes)
                                            .is_ok()
                                        {
                                            if let Some(att) = build_image_media_attachment(&bytes, "feishu-image.png") {
                                                media.push(att);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let mut card = FeishuStreamingCard::create_and_send(
                            &http, &domain_c, &token, &chat_id,
                        );
                        let mut last_edit = Instant::now();
                        let reply = run_im_agent_turn_with_media(
                            &store_c,
                            caller_c,
                            route_c,
                            &ws_root_c,
                            &ch_c,
                            &chat_id,
                            &sender_id,
                            &text,
                            media,
                            |acc| {
                                if let Some(ref mut c) = card {
                                    if !acc.trim().is_empty()
                                        && last_edit.elapsed()
                                            >= Duration::from_millis(STREAM_EDIT_INTERVAL_MS)
                                    {
                                        c.update_content(acc);
                                        last_edit = Instant::now();
                                    }
                                }
                            },
                        )
                        .unwrap_or_else(|e| format!("Error: {e}"));

                        if let Some(ref mut c) = card {
                            c.finish(&reply);
                        } else {
                            let _ = feishu_send_text_message(
                                &http, &domain_c, &token, &chat_id, &reply,
                            );
                        }
                    });
            }
        }
    }
    Ok(())
}

// ============================================================================
// 5. Personal WeChat Official Tencent iLink Bot API (QR Login + Long-Poll)
// ============================================================================

fn ilink_random_wechat_uin() -> String {
    let rng = SystemRandom::new();
    let mut b = [0u8; 4];
    let _ = rng.fill(&mut b);
    let n = u32::from_be_bytes(b);
    BASE64.encode(n.to_string().as_bytes())
}

fn ilink_base_info() -> Value {
    json!({
        "channel_version": "2.4.8",
        "bot_agent": format!("Nola/{}", env!("CARGO_PKG_VERSION")),
    })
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
        return Err(format!("weixin ilink HTTP {status}: {raw}"));
    }
    if raw.trim().is_empty() {
        return Ok(json!({ "ret": 0 }));
    }
    serde_json::from_str(&raw).map_err(|e| format!("weixin ilink invalid JSON: {e}"))
}

/// Step 1 of WeChat iLink QR login: fetch QR code token and scannable URL.
pub fn weixin_ilink_start_qr_login(
    base_url: Option<&str>,
    local_tokens: &[String],
) -> Result<Value, String> {
    let base = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_WEIXIN_ILINK_BASE)
        .trim_end_matches('/');
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{base}/ilink/bot/get_bot_qrcode?bot_type=3");
    let resp = client
        .post(&url)
        .header("Content-Type", "application/json")
        .header("iLink-App-Id", "bot")
        .json(&json!({ "local_token_list": local_tokens }))
        .send()
        .map_err(|e| format!("weixin get_bot_qrcode failed: {e}"))?;
    let status = resp.status();
    let raw = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("weixin get_bot_qrcode HTTP {status}: {raw}"));
    }
    let body: Value =
        serde_json::from_str(&raw).map_err(|e| format!("weixin qr invalid JSON: {e}"))?;
    let qrcode = body
        .get("qrcode")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("weixin qr response missing qrcode: {body}"))?;
    Ok(json!({
        "qrcode": qrcode,
        "qrcode_img_content": body.get("qrcode_img_content").and_then(Value::as_str).unwrap_or(""),
        "base_url": base,
    }))
}

/// Step 2 of WeChat iLink QR login: poll QR status and persist `bot_token` to Vault on confirm.
pub fn weixin_ilink_poll_qr_status(
    store: &Store,
    vault: Option<&Vault>,
    channel_id: &str,
    base_url: Option<&str>,
    qrcode: &str,
) -> Result<Value, String> {
    let base = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_WEIXIN_ILINK_BASE)
        .trim_end_matches('/');
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(40))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!(
        "{base}/ilink/bot/get_qrcode_status?qrcode={}",
        url::form_urlencoded::byte_serialize(qrcode.as_bytes()).collect::<String>()
    );
    let resp = client
        .get(&url)
        .header("iLink-App-ClientVersion", "1")
        .send()
        .map_err(|e| format!("weixin get_qrcode_status failed: {e}"))?;
    let status = resp.status();
    let raw = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("weixin get_qrcode_status HTTP {status}: {raw}"));
    }
    let body: Value =
        serde_json::from_str(&raw).map_err(|e| format!("weixin qr status invalid JSON: {e}"))?;
    let qr_status = body
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("wait")
        .to_string();

    if qr_status == "confirmed" {
        if let Some(bot_token) = body
            .get("bot_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            if let Some(v) = vault {
                v.set_secret(
                    &format!("{CANONICAL_CHANNEL_SECRET_PREFIX}{channel_id}"),
                    bot_token,
                )
                .map_err(|e| e.to_string())?;
            }
            let mut cfg = load_im_channel_config(store, channel_id);
            if let Some(new_base) = body
                .get("baseurl")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                cfg.weixin_base_url = Some(new_base.trim().to_string());
            } else if cfg.weixin_base_url.is_none() {
                cfg.weixin_base_url = Some(base.to_string());
            }
            if let Some(acc) = body
                .get("ilink_bot_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                cfg.weixin_account_id = Some(acc.trim().to_string());
            }
            if let Some(owner) = body
                .get("ilink_user_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                if !cfg.allowed_users.iter().any(|u| u == owner) {
                    cfg.allowed_users.push(owner.to_string());
                }
            }
            save_im_channel_config(store, channel_id, &cfg)?;
        }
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
    let url = format!("{}/ilink/bot/sendmessage", base_url.trim_end_matches('/'));
    for chunk in split_text_chunks(text, 1800) {
        let mut msg = json!({
            "from_user_id": "",
            "to_user_id": to_user_id,
            "client_id": format!("nola-wx-{}", new_id()),
            "message_type": 2,
            "message_state": 2,
            "item_list": [{
                "type": 1,
                "text_item": { "text": chunk }
            }]
        });
        if let Some(ct) = context_token.filter(|s| !s.is_empty()) {
            msg["context_token"] = json!(ct);
        }
        let body = json!({
            "msg": msg,
            "base_info": ilink_base_info(),
        });
        let res = ilink_authed_post(client, &url, bot_token, &body)?;
        let ret = res.get("ret").and_then(Value::as_i64).unwrap_or(0);
        if ret != 0 {
            return Err(format!("weixin sendmessage failed ret={ret}: {res}"));
        }
    }
    Ok(())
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
    let cfg = load_im_channel_config(store, &channel.id);
    let base_url = cfg
        .weixin_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_WEIXIN_ILINK_BASE);

    let buf_key = format!("{WEIXIN_BUF_KV_PREFIX}{}", channel.id);
    let cur_buf = store
        .get_kv(&buf_key)
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(ToString::to_string))
        .unwrap_or_default();

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(timeout_ms + 10_000))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("{}/ilink/bot/getupdates", base_url.trim_end_matches('/'));
    let res = ilink_authed_post(
        &client,
        &url,
        bot_token,
        &json!({
            "get_updates_buf": cur_buf,
            "base_info": ilink_base_info(),
        }),
    )?;

    let ret = res.get("ret").and_then(Value::as_i64).unwrap_or(0);
    let errcode = res.get("errcode").and_then(Value::as_i64).unwrap_or(0);
    if ret == -14 || errcode == -14 {
        return Err("weixin_ilink_session_expired (-14): re-scan QR code to re-authenticate".into());
    }
    if ret != 0 {
        return Err(format!("weixin getupdates error ret={ret}: {res}"));
    }

    if let Some(next_buf) = res
        .get("get_updates_buf")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let _ = store.set_kv(&buf_key, &json!(next_buf));
    }
    let next_timeout_ms = res
        .get("longpolling_timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(35_000)
        .clamp(5_000, 60_000);

    let msgs = res
        .get("msgs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut processed = 0usize;
    for msg in msgs {
        // Only handle user-sent messages (message_type == 1).
        if msg.get("message_type").and_then(Value::as_i64).unwrap_or(1) != 1 {
            continue;
        }
        let from_user = msg
            .get("from_user_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if from_user.is_empty() {
            continue;
        }
        let ctx_token = msg
            .get("context_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let ctx_key = format!(
            "{WEIXIN_CTX_KV_PREFIX}{}:{}",
            channel.id,
            sanitize_session_segment(&from_user)
        );
        if let Some(ref ct) = ctx_token {
            let _ = store.set_kv(&ctx_key, &json!(ct));
        }
        let effective_ctx = ctx_token.or_else(|| {
            store
                .get_kv(&ctx_key)
                .ok()
                .flatten()
                .and_then(|v| v.as_str().map(ToString::to_string))
        });

        let mut text_parts = Vec::new();
        let mut pending_img_urls = Vec::new();
        if let Some(items) = msg.get("item_list").and_then(Value::as_array) {
            for item in items {
                let itype = item.get("type").and_then(Value::as_i64).unwrap_or(0);
                if itype == 1 {
                    if let Some(t) = item.pointer("/text_item/text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            text_parts.push(t.trim().to_string());
                        }
                    }
                } else if itype == 2 {
                    if let Some(u) = item
                        .pointer("/image_item/media/full_url")
                        .or_else(|| item.pointer("/image_item/url"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        pending_img_urls.push(u.to_string());
                    }
                } else if itype == 3 {
                    // WeChat cloud auto-transcribed voice text when present.
                    if let Some(t) = item
                        .pointer("/voice_item/text")
                        .or_else(|| item.pointer("/voice_item/asr_text"))
                        .and_then(Value::as_str)
                    {
                        if !t.trim().is_empty() {
                            text_parts.push(t.trim().to_string());
                        }
                    }
                }
            }
        }
        let text = text_parts.join("\n");
        if text.is_empty() && pending_img_urls.is_empty() {
            continue;
        }

        match evaluate_sender_access(store, &channel.id, &from_user) {
            ImAccessDecision::PairingRequired { code } => {
                let notice = pairing_notice_text(&channel.id, &from_user, &code);
                let _ = weixin_ilink_send_text(
                    &client,
                    base_url,
                    bot_token,
                    &from_user,
                    effective_ctx.as_deref(),
                    &notice,
                );
                processed += 1;
                continue;
            }
            ImAccessDecision::Allowed => {}
        }

        let mut media = Vec::new();
        if !pending_img_urls.is_empty() {
            if let Ok(media_client) = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .build()
            {
                for raw_url in &pending_img_urls {
                    let Ok(valid_url) = validate_public_http_url(raw_url) else {
                        continue;
                    };
                    if let Ok(mut resp) = media_client.get(valid_url).send() {
                        if resp.status().is_success() {
                            let mut bytes = Vec::new();
                            if resp
                                .by_ref()
                                .take((MAX_INBOUND_IMAGE_BYTES + 1) as u64)
                                .read_to_end(&mut bytes)
                                .is_ok()
                            {
                                if let Some(att) =
                                    build_image_media_attachment(&bytes, "weixin-image.jpg")
                                {
                                    media.push(att);
                                }
                            }
                        }
                    }
                }
            }
        }
        if text.is_empty() && media.is_empty() {
            continue;
        }

        let reply = run_im_agent_turn_with_media(
            store,
            Arc::clone(&caller),
            route.clone(),
            workspace_root,
            channel,
            &from_user,
            &from_user,
            &text,
            media,
            |_| {},
        )
        .unwrap_or_else(|e| format!("Error: {e}"));

        let _ = weixin_ilink_send_text(
            &client,
            base_url,
            bot_token,
            &from_user,
            effective_ctx.as_deref(),
            &reply,
        );
        processed += 1;
    }

    Ok((processed, next_timeout_ms))
}

// ============================================================================
// 6. Multi-Channel Persistent Gateway Runner (Used by WebHost Worker & CLI)
// ============================================================================

/// Maintain dedicated background threads for all enabled long-connection / long-poll
/// IM channels (Telegram, Feishu/Lark WebSocket, WeChat iLink) without blocking each other.
pub struct ImGatewaySupervisor {
    active: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl ImGatewaySupervisor {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(HashMap::new()),
        }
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
        let channels: Vec<MessagingChannel> = store
            .list_module_records(KIND_MESSAGING)
            .unwrap_or_default();
        let enabled_ids: std::collections::BTreeSet<String> = channels
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.id.clone())
            .collect();

        let Ok(mut guard) = self.active.lock() else {
            return;
        };
        // Stop threads for disabled or removed channels.
        guard.retain(|id, stop_flag| {
            if !enabled_ids.contains(id) {
                stop_flag.store(true, Ordering::Relaxed);
                false
            } else {
                true
            }
        });

        for ch in channels {
            if !ch.enabled || guard.contains_key(&ch.id) {
                continue;
            }
            let kind = ch.kind.trim().to_ascii_lowercase();
            let secret = resolve_channel_secret(store, vault.as_ref(), &ch.id);
            let cfg = load_im_channel_config(store, &ch.id);

            let should_spawn = match kind.as_str() {
                "telegram" => secret.is_some(),
                "feishu" | "lark" => {
                    secret.is_some()
                        && cfg
                            .feishu_app_id
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty())
                }
                "weixin" | "wechat" => secret.is_some(),
                _ => false,
            };
            if !should_spawn {
                continue;
            }
            let Some(secret_val) = secret else {
                continue;
            };

            let ch_stop = Arc::new(AtomicBool::new(false));
            guard.insert(ch.id.clone(), Arc::clone(&ch_stop));

            let store_c = store.clone();
            let ws_root_c = workspace_root.to_path_buf();
            let route_fn = Arc::clone(&route_provider);
            let caller_fn = Arc::clone(&caller_provider);
            let global_stop = Arc::clone(global_shutdown);

            let _ = std::thread::Builder::new()
                .name(format!(
                    "nola-im-{kind}-{}",
                    ch.id.chars().take(8).collect::<String>()
                ))
                .spawn(move || {
                    let mut wx_timeout_ms = 35_000u64;
                    while !global_stop.load(Ordering::Relaxed) && !ch_stop.load(Ordering::Relaxed) {
                        let Some(route) = route_fn() else {
                            std::thread::sleep(Duration::from_secs(3));
                            continue;
                        };
                        let caller = caller_fn();
                        match kind.as_str() {
                            "telegram" => {
                                if poll_telegram_long_once(
                                    &store_c,
                                    caller,
                                    route,
                                    &ws_root_c,
                                    &ch,
                                    &secret_val,
                                    25,
                                )
                                .is_err()
                                {
                                    std::thread::sleep(Duration::from_secs(3));
                                }
                            }
                            "feishu" | "lark" => {
                                let app_id =
                                    cfg.feishu_app_id.clone().unwrap_or_default();
                                let default_dom = if kind == "lark" {
                                    DEFAULT_LARK_DOMAIN
                                } else {
                                    DEFAULT_FEISHU_DOMAIN
                                };
                                let domain = cfg
                                    .feishu_domain
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(default_dom);
                                let _ = run_feishu_ws_session(
                                    &store_c,
                                    caller,
                                    route,
                                    &ws_root_c,
                                    &ch,
                                    &app_id,
                                    &secret_val,
                                    domain,
                                    &ch_stop,
                                );
                                if !global_stop.load(Ordering::Relaxed)
                                    && !ch_stop.load(Ordering::Relaxed)
                                {
                                    std::thread::sleep(Duration::from_secs(3));
                                }
                            }
                            "weixin" | "wechat" => {
                                match poll_weixin_ilink_once(
                                    &store_c,
                                    caller,
                                    route,
                                    &ws_root_c,
                                    &ch,
                                    &secret_val,
                                    wx_timeout_ms,
                                ) {
                                    Ok((_, next_ms)) => wx_timeout_ms = next_ms,
                                    Err(err) if err.contains("-14") => {
                                        // Session expired: back off for 60s before re-checking.
                                        for _ in 0..60 {
                                            if global_stop.load(Ordering::Relaxed)
                                                || ch_stop.load(Ordering::Relaxed)
                                            {
                                                break;
                                            }
                                            std::thread::sleep(Duration::from_secs(1));
                                        }
                                    }
                                    Err(_) => std::thread::sleep(Duration::from_secs(3)),
                                }
                            }
                            _ => break,
                        }
                    }
                });
        }
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.active.lock() {
            for (_, stop) in guard.drain() {
                stop.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Default for ImGatewaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}
