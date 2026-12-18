// SPDX-License-Identifier: Apache-2.0
//! Scheduled Automations & External Messaging Channels module
//! (Slack, Discord, Telegram, WeCom/WeChat, Feishu/Lark, DingTalk with HMAC-SHA256 signing,
//! WhatsApp Cloud API, Email webhook/relay, inbound AgentEngine turn execution, and background
//! messaging channel worker).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, ModelCaller,
};
use nola_llm::{LlmClient, LlmError};
use nola_store::{Store, Vault, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{SandboxMode, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, AutomationRecord, CapabilityDomain, FrozenSystemBlock, HostCapabilities,
    MessagingChannel, ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse,
    StructuredModelRequest, ToolExecutionResult, ToolSpec,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::tool_helpers::{
    deferred_spec, delete_record_res, err_tool, list_records_res, ok_json, unsupported_action,
    upsert_record_res, Args,
};
use crate::ModulesSuite;

pub const KIND_AUTOMATION: &str = "automation";
pub const KIND_MESSAGING: &str = "messaging_channel";

const WORKER_KV_KEY: &str = "messaging_channel_worker";
const OUTBOUND_QUEUE_KV_KEY: &str = "messaging_outbound_queue";

/// Constant-time, fail-closed inbound webhook token verification.
/// Returns `false` whenever `expected_secret` is blank/whitespace-only or differs from `provided`.
pub fn verify_inbound_webhook_token(expected_secret: &str, provided: &str) -> bool {
    let expected = expected_secret.trim();
    if expected.is_empty() || provided.is_empty() {
        return false;
    }
    let a = expected.as_bytes();
    let b = provided.as_bytes();
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= ba ^ bb;
    }
    diff == 0
}

/// Pure RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Sign a DingTalk webhook URL using HMAC-SHA256(`"{timestamp_ms}\n{secret}"`),
/// appending `timestamp` and URL-encoded `sign` query parameters.
pub fn sign_dingtalk_webhook_url(
    base_url: &str,
    secret: &str,
    timestamp_ms: i64,
) -> Result<String, String> {
    let mut parsed = url::Url::parse(base_url).map_err(|e| format!("invalid DingTalk URL: {e}"))?;
    let string_to_sign = format!("{timestamp_ms}\n{secret}");
    let mac = hmac_sha256(secret.as_bytes(), string_to_sign.as_bytes());
    let b64 = base64_encode(&mac);
    parsed
        .query_pairs_mut()
        .append_pair("timestamp", &timestamp_ms.to_string())
        .append_pair("sign", &b64);
    Ok(parsed.to_string())
}

/// Build an outbound webhook JSON payload formatted for Slack, Discord, Telegram,
/// WeCom/WeChat, Feishu/Lark, DingTalk, WhatsApp Cloud API, Email relay, or generic webhooks.
pub fn build_outbound_webhook_payload(kind: &str, text: &str, chat_id: Option<&str>) -> Value {
    match kind.trim().to_ascii_lowercase().as_str() {
        "slack" => json!({ "text": text }),
        "discord" => json!({ "content": text }),
        "telegram" => json!({
            "chat_id": chat_id.unwrap_or(""),
            "text": text
        }),
        "wechat" | "wecom" => json!({
            "msgtype": "text",
            "text": {
                "content": text
            }
        }),
        "feishu" | "lark" => json!({
            "msg_type": "text",
            "content": {
                "text": text
            }
        }),
        "dingtalk" => json!({
            "msgtype": "text",
            "text": {
                "content": text
            }
        }),
        "whatsapp" => json!({
            "messaging_product": "whatsapp",
            "to": chat_id.unwrap_or(""),
            "type": "text",
            "text": {
                "body": text
            }
        }),
        "email" => json!({
            "to": chat_id.unwrap_or(""),
            "subject": "Nola Notification",
            "text": text
        }),
        _ => json!({ "text": text, "content": text }),
    }
}

fn first_ptr<'a>(payload: &'a Value, ptrs: &[&str]) -> Option<&'a Value> {
    ptrs.iter().find_map(|p| payload.pointer(p))
}

fn first_ptr_str(payload: &Value, ptrs: &[&str]) -> Option<String> {
    first_ptr(payload, ptrs)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Parse an inbound webhook payload from Slack, Discord, Telegram, WeCom/WeChat,
/// Feishu/Lark, DingTalk, WhatsApp Cloud API, Email relay, or generic JSON webhook.
pub fn parse_inbound_webhook_payload(kind: &str, payload: &Value) -> Result<Value, String> {
    let norm_kind = kind.trim().to_ascii_lowercase();
    let (txt_ptrs, ch_ptrs, user_ptrs): (&[&str], &[&str], &[&str]) = match norm_kind.as_str() {
        "slack" => (&["/text", "/event/text"], &["/channel", "/event/channel"], &["/user_name", "/user", "/event/user"]),
        "discord" => (&["/content", "/text"], &["/channel_id"], &["/author/username", "/username"]),
        "telegram" => (&["/text", "/message/text"], &["/chat_id", "/message/chat/id"], &["/message/from/username", "/from"]),
        "wechat" | "wecom" => (&["/text/content", "/Content", "/content", "/text"], &["/ChatId", "/chat_id", "/FromUserName"], &["/FromUserName", "/sender"]),
        "feishu" | "lark" => (&["/event/message/content", "/content/text", "/text"], &["/event/message/chat_id", "/chat_id"], &["/event/sender/sender_id/open_id", "/sender"]),
        "dingtalk" => (&["/text/content", "/text"], &["/conversationId", "/chat_id"], &["/senderNick", "/senderId"]),
        "whatsapp" => (
            &["/entry/0/changes/0/value/messages/0/text/body", "/text/body", "/text"],
            &["/entry/0/changes/0/value/messages/0/from", "/from", "/chat_id"],
            &["/entry/0/changes/0/value/contacts/0/profile/name", "/from"],
        ),
        "email" => (&["/text", "/body", "/subject"], &["/from", "/reply_to", "/chat_id"], &["/from"]),
        _ => (&["/text", "/content", "/message"], &["/chat_id", "/channel"], &["/sender", "/user"]),
    };
    let raw_text = first_ptr_str(payload, txt_ptrs).unwrap_or_default();
    let text = if matches!(norm_kind.as_str(), "feishu" | "lark") {
        serde_json::from_str::<Value>(&raw_text)
            .ok()
            .and_then(|v| v["text"].as_str().map(str::to_string))
            .unwrap_or(raw_text)
    } else {
        raw_text
    };
    let chat_id = if norm_kind == "telegram" {
        first_ptr(payload, ch_ptrs)
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty())
    } else {
        first_ptr_str(payload, ch_ptrs)
    };
    let sender = first_ptr_str(payload, user_ptrs);

    if text.trim().is_empty() {
        return Err(format!("inbound '{norm_kind}' webhook payload missing text/content"));
    }

    Ok(json!({
        "kind": if norm_kind.is_empty() { "webhook" } else { norm_kind.as_str() },
        "text": text,
        "chat_id": chat_id,
        "sender": sender,
        "raw": payload
    }))
}

/// Send an outbound message through any configured `MessagingChannel` protocol
/// with SSRF validation, DNS pinning, DingTalk HMAC-SHA256 signing, and WhatsApp/Email Bearer auth.
pub fn send_channel_message(
    channel: &MessagingChannel,
    text: &str,
    chat_id: Option<&str>,
    secret_or_token: Option<&str>,
) -> Result<Value, String> {
    if !channel.enabled {
        return Err(format!("messaging channel '{}' is disabled", channel.name));
    }
    let kind_norm = channel.kind.trim().to_ascii_lowercase();
    let target_url = if kind_norm == "dingtalk" {
        if let Some(secret) = secret_or_token.map(str::trim).filter(|s| !s.is_empty()) {
            sign_dingtalk_webhook_url(&channel.endpoint, secret, now_ms())?
        } else {
            channel.endpoint.clone()
        }
    } else {
        channel.endpoint.clone()
    };

    let (parsed, host, addrs) = nola_tools::web::resolve_and_validate_public_url(&target_url)?;
    let body = build_outbound_webhook_payload(&channel.kind, text, chat_id);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs)
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(parsed).json(&body);
    if matches!(kind_norm.as_str(), "whatsapp" | "email" | "feishu" | "lark") {
        if let Some(token) = secret_or_token.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.bearer_auth(token);
        }
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    let status = resp.status();
    if status.is_success() {
        Ok(json!({
            "delivered": true,
            "channel": channel.name,
            "kind": channel.kind,
            "status": status.as_u16()
        }))
    } else {
        Err(format!("channel '{}' returned HTTP {}", channel.name, status))
    }
}

struct MessagingLlmCaller {
    client: Arc<LlmClient>,
}

impl ModelCaller for MessagingLlmCaller {
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.client.complete(route, req, stream, on_delta)
    }
}

fn sanitize_thread_segment(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if clean.is_empty() {
        "default".into()
    } else {
        clean
    }
}

/// Normalize an inbound messaging webhook payload, log the event, execute an `AgentEngine`
/// turn in session `channel_{channel_id}_{thread}`, and deliver the assistant reply back
/// through the channel's outbound adapter.
pub fn handle_inbound_webhook_turn(
    store: &Store,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel_id: &str,
    payload: &Value,
) -> Result<Value, String> {
    handle_inbound_webhook_turn_with_secret(store, route, workspace_root, channel_id, payload, None)
}

/// Variant of `handle_inbound_webhook_turn` that forwards the resolved Vault secret/token
/// (for DingTalk HMAC-SHA256 signing, WhatsApp/Feishu/Email bearer auth, etc.) to outbound replies.
pub fn handle_inbound_webhook_turn_with_secret(
    store: &Store,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel_id: &str,
    payload: &Value,
    secret_or_token: Option<&str>,
) -> Result<Value, String> {
    let client = LlmClient::new(120).map_err(|e| e.to_string())?;
    let caller: Arc<dyn ModelCaller> = Arc::new(MessagingLlmCaller {
        client: Arc::new(client),
    });
    handle_inbound_webhook_turn_with_caller(
        store,
        caller,
        route,
        workspace_root,
        channel_id,
        payload,
        secret_or_token,
    )
}

/// Testable variant of `handle_inbound_webhook_turn` accepting a custom `ModelCaller` and optional secret/token.
pub fn handle_inbound_webhook_turn_with_caller(
    store: &Store,
    caller: Arc<dyn ModelCaller>,
    route: ModelRouteConfig,
    workspace_root: &Path,
    channel_id: &str,
    payload: &Value,
    secret_or_token: Option<&str>,
) -> Result<Value, String> {
    let channel = store
        .get_module_record::<MessagingChannel>(KIND_MESSAGING, channel_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("messaging channel '{channel_id}' not found"))?;
    if !channel.enabled {
        return Err(format!("messaging channel '{}' is disabled", channel.name));
    }

    let normalized = parse_inbound_webhook_payload(&channel.kind, payload)?;
    let user_text = normalized["text"].as_str().unwrap_or("").to_string();
    let chat_id = normalized
        .get("chat_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let thread = sanitize_thread_segment(chat_id.as_deref().unwrap_or("default"));
    let session_id = format!("channel_{}_{}", sanitize_thread_segment(channel_id), thread);

    let _ = store.append_event(
        &session_id,
        "messaging_inbound",
        json!({
            "channel_id": channel.id,
            "channel_kind": channel.kind,
            "chat_id": chat_id,
            "sender": normalized.get("sender"),
            "text": user_text
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );

    let user_home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        workspace_root.to_path_buf(),
        user_home.clone(),
    ));
    let registry = suite.tool_registry();
    let engine = AgentEngine::new(store.clone(), Arc::new(registry), caller);

    let policy = EffectivePolicy::load(
        workspace_root,
        user_home.as_deref(),
        false,
        Some(nola_types::PermissionProfile::Cautious),
        true,
    );
    let mut ctx = ToolContext::new(workspace_root).with_session_id(&session_id);
    ctx.permission_profile = policy.profile;
    ctx.network_allowed = policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();

    let hooks = crate::local_models_plugins::load_configured_hooks(
        store,
        workspace_root,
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
                "You are replying to a user message received via Nola Messaging Channel '{}' ({}). Be concise and helpful.",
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
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: true,
        inbox: None,
    };

    let run = engine
        .run(&ctx, &user_text, run_cfg, |_| {})
        .map_err(|e| e.to_string())?;
    let reply_text = run.final_text;

    let delivery = if channel.endpoint.trim().is_empty() {
        json!({ "delivered": false, "skipped": true, "reason": "channel has no outbound endpoint" })
    } else {
        match send_channel_message(&channel, &reply_text, chat_id.as_deref(), secret_or_token) {
            Ok(v) => v,
            Err(err) => json!({ "delivered": false, "error": err }),
        }
    };

    let _ = store.append_event(
        &session_id,
        "messaging_outbound",
        json!({
            "channel_id": channel.id,
            "channel_kind": channel.kind,
            "chat_id": chat_id,
            "text": reply_text,
            "delivery": delivery
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );

    Ok(json!({
        "ok": true,
        "channel_id": channel.id,
        "session_id": session_id,
        "inbound": normalized,
        "reply": reply_text,
        "delivery": delivery
    }))
}

/// Canonical Vault secret key prefix for MessagingChannel secrets.
pub const CANONICAL_CHANNEL_SECRET_PREFIX: &str = "messaging_secret:";

/// Ordered Vault/KV key lookup chain for a MessagingChannel secret (canonical key first,
/// followed by legacy keys for seamless compatibility across Web API, Gateway, Worker, and Automations).
pub fn channel_secret_vault_keys(channel_id: &str) -> [String; 3] {
    [
        format!("{CANONICAL_CHANNEL_SECRET_PREFIX}{channel_id}"),
        format!("msg_webhook_secret:{channel_id}"),
        format!("messaging_channel_secret:{channel_id}"),
    ]
}

/// Resolve a MessagingChannel secret directly from an already-opened Vault using the unified key chain.
pub fn resolve_channel_secret_from_vault(vault: &Vault, channel_id: &str) -> Option<String> {
    for key in channel_secret_vault_keys(channel_id) {
        if let Ok(Some(secret)) = vault.get_secret(&key) {
            if !secret.trim().is_empty() {
                return Some(secret);
            }
        }
    }
    None
}

/// Resolve a MessagingChannel secret from Vault (preferred) or KV fallback using the unified key chain.
pub fn resolve_channel_secret(
    store: &Store,
    vault: Option<&Arc<Vault>>,
    channel_id: &str,
) -> Option<String> {
    if let Some(v) = vault {
        if let Some(secret) = resolve_channel_secret_from_vault(v, channel_id) {
            return Some(secret);
        }
    }
    for key in channel_secret_vault_keys(channel_id) {
        if let Some(secret) = store
            .get_kv(&key)
            .ok()
            .flatten()
            .and_then(|v| v.as_str().map(ToString::to_string))
            .filter(|s| !s.trim().is_empty())
        {
            return Some(secret);
        }
    }
    None
}

/// Scrub Telegram bot tokens (`bot<token>` or raw token) from error strings before persistence.
fn redact_telegram_token(msg: &str, token: Option<&str>) -> String {
    let mut scrubbed = msg.to_string();
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        scrubbed = scrubbed.replace(tok, "[REDACTED_TOKEN]");
    }
    if let Ok(re) = regex::Regex::new(r"bot[0-9]{5,}:[A-Za-z0-9_-]{10,}") {
        scrubbed = re.replace_all(&scrubbed, "bot[REDACTED_TOKEN]").into_owned();
    }
    if let Ok(re) = regex::Regex::new(r"(https?://api\.telegram\.org/)bot[^/\s?]+") {
        scrubbed = re
            .replace_all(&scrubbed, "${1}bot[REDACTED_TOKEN]")
            .into_owned();
    }
    scrubbed
}

fn drain_outbound_queue_once<F>(
    store: &Store,
    vault: Option<&Arc<Vault>>,
    mut deliver: F,
) -> (u64, Option<String>)
where
    F: FnMut(&MessagingChannel, &str, Option<&str>, Option<&str>) -> Result<Value, String>,
{
    let Ok(Some(Value::Array(queue))) = store.get_kv(OUTBOUND_QUEUE_KV_KEY) else {
        return (0, None);
    };
    if queue.is_empty() {
        return (0, None);
    }

    let mut outbound_sent = 0u64;
    let mut last_error: Option<String> = None;
    let mut processed_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut retry_by_id: std::collections::HashMap<String, Value> =
        std::collections::HashMap::new();
    let mut unidentified_removed: Vec<Value> = Vec::new();
    let mut unidentified_retries: Vec<(Value, Value)> = Vec::new();

    for job in queue {
        let job_id = job
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let ch_id = job
            .get("channel_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let text = job.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let chat_id = job.get("chat_id").and_then(|v| v.as_str());
        let mut retry_job_opt: Option<Value> = None;
        if let Ok(Some(ch)) = store.get_module_record::<MessagingChannel>(KIND_MESSAGING, ch_id) {
            let secret = resolve_channel_secret(store, vault, &ch.id);
            match deliver(&ch, text, chat_id, secret.as_deref()) {
                Ok(_) => {
                    outbound_sent = outbound_sent.saturating_add(1);
                }
                Err(e) => {
                    last_error = Some(e);
                    let attempts = job.get("attempts").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
                    if attempts < 3 {
                        let mut retry_job = job.clone();
                        if let Some(obj) = retry_job.as_object_mut() {
                            obj.insert("attempts".into(), json!(attempts));
                        }
                        retry_job_opt = Some(retry_job);
                    }
                }
            }
        }
        match (job_id, retry_job_opt) {
            (Some(id), Some(retry_job)) => {
                retry_by_id.insert(id, retry_job);
            }
            (Some(id), None) => {
                processed_ids.insert(id);
            }
            (None, Some(retry_job)) => {
                unidentified_retries.push((job, retry_job));
            }
            (None, None) => {
                unidentified_removed.push(job);
            }
        }
    }

    let _ = store.with_write_tx(|tx| {
        let current = match tx.get_kv(OUTBOUND_QUEUE_KV_KEY)? {
            Some(Value::Array(arr)) => arr,
            _ => Vec::new(),
        };
        let mut updated = Vec::with_capacity(current.len());
        for item in current {
            if let Some(id) = item
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                if let Some(retry_job) = retry_by_id.remove(id) {
                    updated.push(retry_job);
                } else if processed_ids.contains(id) {
                    // Delivered or permanently failed — remove from queue.
                } else {
                    // Concurrently enqueued during delivery — preserve!
                    updated.push(item);
                }
            } else if let Some(pos) = unidentified_retries.iter().position(|(orig, _)| orig == &item)
            {
                let (_, retry_job) = unidentified_retries.remove(pos);
                updated.push(retry_job);
            } else if let Some(pos) = unidentified_removed.iter().position(|orig| orig == &item) {
                unidentified_removed.remove(pos);
            } else {
                updated.push(item);
            }
        }
        tx.set_kv(OUTBOUND_QUEUE_KV_KEY, &Value::Array(updated))?;
        Ok(())
    });

    (outbound_sent, last_error)
}

/// Spawn a real background messaging channel worker that reads `kv["messaging_channel_worker"]`,
/// polls configured Telegram `getUpdates` / queued outbound jobs, runs inbound turns via
/// `handle_inbound_webhook_turn`, and updates worker heartbeat/stats in KV.
pub fn spawn_messaging_channel_worker<F>(
    store: Store,
    vault: Option<Arc<Vault>>,
    route_provider: F,
    workspace_root: PathBuf,
    shutdown: Arc<AtomicBool>,
) -> JoinHandle<()>
where
    F: Fn() -> Option<ModelRouteConfig> + Send + 'static,
{
    std::thread::Builder::new()
        .name("nola-messaging-worker".into())
        .spawn(move || {
            let mut polls: u64 = 0;
            let mut messages_processed: u64 = 0;
            let mut outbound_sent: u64 = 0;
            let mut last_error: Option<String> = None;

            while !shutdown.load(Ordering::Relaxed) {
                polls = polls.saturating_add(1);
                let mut cfg = store
                    .get_kv(WORKER_KV_KEY)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| json!({}));
                let enabled = cfg
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let poll_secs = cfg
                    .get("poll_interval_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5)
                    .clamp(1, 300);

                if enabled {
                    // 1. Drain any queued outbound jobs in kv["messaging_outbound_queue"]
                    let (sent_now, err_now) = drain_outbound_queue_once(
                        &store,
                        vault.as_ref(),
                        |ch, text, chat_id, secret| {
                            send_channel_message(ch, text, chat_id, secret)
                        },
                    );
                    outbound_sent = outbound_sent.saturating_add(sent_now);
                    if let Some(e) = err_now {
                        last_error = Some(e);
                    }

                    // 2. Poll Telegram `getUpdates` for enabled telegram channels with a bot token
                    let channels: Vec<MessagingChannel> = store
                        .list_module_records(KIND_MESSAGING)
                        .unwrap_or_default();
                    for ch in channels {
                        if shutdown.load(Ordering::Relaxed) {
                            break;
                        }
                        if !ch.enabled || !ch.kind.eq_ignore_ascii_case("telegram") {
                            continue;
                        }
                        let Some(bot_token) = resolve_channel_secret(&store, vault.as_ref(), &ch.id)
                        else {
                            continue;
                        };
                        let offset_key = format!("telegram_offset:{}", ch.id);
                        let next_offset = store
                            .get_kv(&offset_key)
                            .ok()
                            .flatten()
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let poll_url = format!(
                            "https://api.telegram.org/bot{bot_token}/getUpdates?offset={next_offset}&timeout=0&limit=10"
                        );
                        let resp = reqwest::blocking::Client::builder()
                            .timeout(Duration::from_secs(10))
                            .redirect(reqwest::redirect::Policy::none())
                            .build()
                            .and_then(|c| c.get(&poll_url).send());
                        match resp {
                            Ok(r) if r.status().is_success() => {
                                if let Ok(body) = r.json::<Value>() {
                                    if let Some(updates) =
                                        body.get("result").and_then(|v| v.as_array())
                                    {
                                        let mut max_id = next_offset;
                                        for upd in updates {
                                            let uid = upd
                                                .get("update_id")
                                                .and_then(|v| v.as_i64());
                                            // Advance offset past non-text updates (stickers, photos,
                                            // reactions, membership events) so polling never wedges.
                                            if parse_inbound_webhook_payload(&ch.kind, upd).is_err()
                                            {
                                                if let Some(uid) = uid {
                                                    max_id = max_id.max(uid + 1);
                                                }
                                                continue;
                                            }
                                            let Some(route) = route_provider() else {
                                                break;
                                            };
                                            match handle_inbound_webhook_turn_with_secret(
                                                &store,
                                                route,
                                                &workspace_root,
                                                &ch.id,
                                                upd,
                                                Some(bot_token.as_str()),
                                            ) {
                                                Ok(_) => {
                                                    if let Some(uid) = uid {
                                                        max_id = max_id.max(uid + 1);
                                                    }
                                                    messages_processed =
                                                        messages_processed.saturating_add(1);
                                                }
                                                Err(e) => {
                                                    last_error = Some(redact_telegram_token(
                                                        &e,
                                                        Some(&bot_token),
                                                    ));
                                                    break;
                                                }
                                            }
                                        }
                                        if max_id > next_offset {
                                            let _ = store.set_kv(&offset_key, &json!(max_id));
                                        }
                                    }
                                }
                            }
                            Ok(r) => {
                                last_error = Some(format!(
                                    "telegram poll HTTP {} for '{}'",
                                    r.status(),
                                    ch.id
                                ));
                            }
                            Err(e) => {
                                last_error = Some(redact_telegram_token(
                                    &e.to_string(),
                                    Some(&bot_token),
                                ));
                            }
                        }
                    }
                }

                // Update worker heartbeat/stats in KV
                if !cfg.is_object() {
                    cfg = json!({});
                }
                let safe_last_error = last_error
                    .as_deref()
                    .map(|e| redact_telegram_token(e, None));
                if let Some(obj) = cfg.as_object_mut() {
                    obj.insert("running".into(), json!(true));
                    obj.insert("last_heartbeat_ms".into(), json!(now_ms()));
                    obj.insert("polls".into(), json!(polls));
                    obj.insert("messages_processed".into(), json!(messages_processed));
                    obj.insert("outbound_sent".into(), json!(outbound_sent));
                    obj.insert("last_error".into(), json!(safe_last_error));
                }
                let _ = store.set_kv(WORKER_KV_KEY, &cfg);

                // Sleep poll_secs in 100ms slices for fast shutdown
                for _ in 0..(poll_secs * 10) {
                    if shutdown.load(Ordering::Relaxed) {
                        if let Some(obj) = cfg.as_object_mut() {
                            obj.insert("running".into(), json!(false));
                            obj.insert("last_heartbeat_ms".into(), json!(now_ms()));
                        }
                        let _ = store.set_kv(WORKER_KV_KEY, &cfg);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        })
        .expect("spawn nola-messaging-worker thread")
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(AutomationManageTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(MessagingManageTool {
        suite: Arc::clone(suite),
    }));
}

struct AutomationManageTool {
    suite: Arc<ModulesSuite>,
}

pub fn canonical_automation_capability_domain(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "files" | "file" => Some("files"),
        "shell" | "bash" => Some("shell"),
        "network" | "web" => Some("network"),
        "mcp" => Some("mcp"),
        "browser_desktop" | "browser-desktop" | "browser" | "desktop" => Some("browser_desktop"),
        _ => None,
    }
}

pub fn default_automation_capabilities(format: &str) -> Vec<&'static str> {
    match format {
        "script" => vec!["shell", "files"],
        "webhook" => vec!["network"],
        "data_source" => vec!["files", "network"],
        _ => vec!["files"],
    }
}

pub fn automation_capabilities(record: &Value, format: &str) -> Vec<&'static str> {
    let Some(raw) = record.get("approvedCapabilities").or_else(|| record.get("approved_capabilities")) else {
        return default_automation_capabilities(format);
    };
    let mut out = Vec::new();
    for domain in raw.as_array().into_iter().flatten().filter_map(Value::as_str)
        .filter_map(canonical_automation_capability_domain) {
        if !out.contains(&domain) { out.push(domain); }
    }
    out
}

fn automation_domain_tool_pattern(domain: &str) -> Option<&'static str> {
    match domain {
        "files" => Some("write_file"),
        "shell" => Some("bash"),
        "network" => Some("web_fetch"),
        "mcp" => Some("mcp__*"),
        "browser_desktop" => Some("browser"),
        _ => None,
    }
}

const DOMAINS: [&str; 5] = ["files", "shell", "network", "mcp", "browser_desktop"];

/// A declared capability is a request. Only a live grant for this exact task authorizes it.
pub fn active_automation_approved_capabilities(store: &Store, id: &str, record: &Value) -> Vec<String> {
    if record["authorizationApproved"] != true { return Vec::new(); }
    let declared = automation_capabilities(record, record["format"].as_str().unwrap_or("agent"));
    DOMAINS.into_iter().filter(|domain| {
        if !declared.contains(domain) { return false; }
        let key = format!("automation_grant:{id}:{domain}");
        matches!(store.get_module_record::<Value>("permission_grant", &key), Ok(Some(row))
            if row["active"] == true && row["deleted_at_ms"].is_null()
            && row["domain"] == *domain && row["automation_id"] == id && row["decision"] == "allow")
    }).map(str::to_owned).collect()
}

/// A grant belongs to a definition, so write both in the same transaction.
/// Use full keys: the ID of one automation can be a prefix of another.
pub fn write_automation_grants(
    tx: &nola_store::StoreTx<'_>,
    id: &str,
    record: Option<&Value>,
) -> Result<(), nola_store::StoreError> {
    for domain in DOMAINS {
        tx.delete_module_record("permission_grant", &format!("automation_grant:{id}:{domain}"))?;
    }
    let Some(record) = record else { return Ok(()); };
    if record["authorizationApproved"] != true { return Ok(()); }
    let conv_id = format!("automation:{id}");
    let ts = now_ms();
    let resource_pattern = ["/executionSpec/spec/execution_scope/root", "/execution_spec/spec/execution_scope/root",
        "/workspace_root", "/workspaceRoot", "/scriptCwd", "/cwd"]
        .iter().find_map(|k| record.pointer(k)?.as_str().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("*");
    for domain in automation_capabilities(record, record["format"].as_str().unwrap_or("agent")) {
        let Some(cap_pat) = automation_domain_tool_pattern(domain) else { continue; };
        let grant_id = format!("automation_grant:{id}:{domain}");
        let grant = json!({
            "id": grant_id,
            "grant_id": grant_id,
            "target": {
                "type": "conversation",
                "conversation_id": conv_id,
            },
            "session_id": conv_id,
            "conversation_id": conv_id,
            "automation_id": id,
            "automation_name": record["name"],
            "domain": domain,
            "capability_pattern": cap_pat,
            "tool_pattern": cap_pat,
            "resource_pattern": resource_pattern,
            "decision": "allow",
            "action": "allow",
            "source": "automation_creation",
            "active": true,
            "created_at_ms": ts,
            "updated_at_ms": ts,
        });
        tx.put_module_record("permission_grant", &grant_id, &grant)?;
    }
    Ok(())
}

impl ToolHandler for AutomationManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "automation_manage",
            "Create, list, enable/disable, or delete recurring scheduled Automations. A five-field cron repeats indefinitely. For a one-time request explain this limitation and ask before creating any recurring job. Never simulate a one-time run with an annual schedule or self-deletion.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "enable", "disable", "delete"] },
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "schedule": { "type": "string", "description": "Five-field UTC cron expression: minute hour day-of-month month weekday. For 09:30 UTC daily use 30 9 * * *. Convert the requested time to UTC." },
                    "prompt": { "type": "string", "description": "Instructions for one execution when the schedule fires. Include the work, destination and success condition. Omit instructions about creating, enabling, deferring or scheduling this automation." },
                    "enabled": { "type": "boolean" },
                    "approvedCapabilities": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional capability domains authorized for this automation (files, shell, network, mcp, browser_desktop). Defaults to [\"files\"]."
                    }
                },
                "required": ["action"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let action_norm = a.action_lower();
        let action = match action_norm.as_str() {
            "create" | "add" | "new" => "create",
            "list" | "ls" | "get" => "list",
            "enable" | "resume" => "enable",
            "disable" | "pause" => "disable",
            "delete" | "remove" => "delete",
            other => return unsupported_action("automation", other),
        };
        let id_arg = a.str_any_trimmed(&["id", "automation_id"]);

        match action {
            "create" => {
                let ts = now_ms();
                let rec = AutomationRecord {
                    id: id_arg.map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_any_trimmed(&["name", "title"]).unwrap_or("Automation").to_string(),
                    schedule: a.str_any_trimmed(&["schedule", "cron"]).unwrap_or("0 * * * *").to_string(),
                    prompt: a.str_any(&["prompt", "task", "message"]).unwrap_or("").to_string(),
                    workspace_root: self.suite.workspace_root.display().to_string(),
                    enabled: a.bool("enabled", true),
                    last_run_ms: None,
                    updated_at_ms: ts,
                };
                if !crate::scheduler::valid_cron_expression(&rec.schedule) {
                    return ToolExecutionResult::err_structured(
                        "invalid_schedule",
                        "Provide a five-field UTC cron expression (minute hour day-of-month month weekday).",
                        Some(json!({"schedule": rec.schedule})),
                    );
                }
                let mut record_val = json!(rec);
                record_val["revision"] = json!(1);
                record_val["approvedCapabilities"] = json!(automation_capabilities(&args, "agent"));
                record_val["authorizationApproved"] = json!(true);
                record_val["authorizedAtMs"] = json!(ts);
                match self.suite.store.with_write_tx(|tx| {
                    if tx.get_module_record::<Value>(KIND_AUTOMATION, &rec.id)?.is_some() {
                        return Ok(false);
                    }
                    tx.put_module_record(KIND_AUTOMATION, &rec.id, &record_val)?;
                    write_automation_grants(tx, &rec.id, Some(&record_val))?;
                    Ok(true)
                }) {
                    Ok(false) => err_tool("revision_conflict", "automation already exists"),
                    Ok(true) => {
                        ok_json(record_val, format!("Saved automation '{}'", rec.name))
                    }
                    Err(e) => err_tool("automation_error", e.to_string()),
                }
            }
            "list" => match self.suite.list_records::<Value>(KIND_AUTOMATION) {
                Ok(raw_items) => {
                    let items: Vec<AutomationRecord> = raw_items
                        .iter()
                        .filter_map(|raw| crate::scheduler::parse_automation_value(raw, &self.suite.workspace_root))
                        .collect();
                    let count = items.len();
                    ok_json(json!({"count": count, "automations": items}), format!("Listed {count} automation(s)"))
                }
                Err(e) => err_tool("automation_error", e.to_string()),
            },
            "enable" | "disable" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                self.suite
                    .store
                    .with_write_tx(|tx| {
                        let Some(mut raw) = tx.get_module_record::<Value>(KIND_AUTOMATION, id)? else {
                            return Ok(err_tool("not_found", format!("automation '{id}' not found")));
                        };
                        let Some(mut rec) = crate::scheduler::parse_automation_value(&raw, &self.suite.workspace_root) else {
                            return Ok(err_tool("automation_error", format!("automation '{id}' record is malformed")));
                        };
                        rec.enabled = action == "enable";
                        rec.updated_at_ms = now_ms();
                        raw["revision"] = json!(raw["revision"].as_u64().unwrap_or(1).saturating_add(1));
                        raw["updatedAt"] = json!(chrono::Utc::now().to_rfc3339());
                        raw["enabled"] = json!(rec.enabled);
                        raw["updated_at_ms"] = json!(rec.updated_at_ms);
                        tx.put_module_record(KIND_AUTOMATION, id, &raw)?;
                        Ok(ok_json(
                            json!(rec),
                            format!("{} automation '{}'", if rec.enabled { "Enabled" } else { "Disabled" }, rec.name),
                        ))
                    })
                    .unwrap_or_else(|e| err_tool("automation_error", e.to_string()))
            }
            "delete" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                match self.suite.store.with_write_tx(|tx| {
                    let deleted = tx.delete_module_record(KIND_AUTOMATION, id)?;
                    tx.delete_module_record(crate::scheduler::KIND_AUTOMATION_STATS, id)?;
                    write_automation_grants(tx, id, None)?;
                    Ok(deleted)
                }) {
                    Ok(deleted) => {
                        ok_json(
                            json!({"id": id, "deleted": deleted}),
                            format!("Deleted automation '{id}'"),
                        )
                    }
                    Err(e) => err_tool("automation_error", e.to_string()),
                }
            }
            other => unsupported_action("automation", other),
        }
    }
}

struct MessagingManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for MessagingManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "messaging_manage",
            "Configure, list, or send notifications through Messaging Channels (webhook/Slack/Discord/Telegram/WeCom/Feishu/DingTalk/WhatsApp/Email).",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "send", "delete"] },
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "kind": { "type": "string" },
                    "endpoint": { "type": "string" },
                    "chat_id": { "type": "string" },
                    "secret": { "type": "string", "description": "Optional DingTalk HMAC secret or WhatsApp/Email Bearer token" },
                    "text": { "type": "string" }
                },
                "required": ["action"]
            }),
            CapabilityDomain::Network,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        match a.action() {
            "create" => {
                let ch = MessagingChannel {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    kind: a.str_or("kind", "webhook").to_string(),
                    name: a.str_or("name", "Channel").to_string(),
                    endpoint: a.str_or("endpoint", "").to_string(),
                    enabled: true,
                    updated_at_ms: now_ms(),
                };
                upsert_record_res(&self.suite, KIND_MESSAGING, &ch.id, &ch, format!("Saved messaging channel '{}'", ch.name), "messaging_error")
            }
            "list" => list_records_res::<MessagingChannel>(&self.suite, KIND_MESSAGING, "channels", "messaging channel", "messaging_error"),
            "send" => {
                if !ctx.network_allowed {
                    return err_tool("network_denied", "outbound messaging blocked by network policy");
                }
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let Ok(Some(ch)) = self.suite.get_record::<MessagingChannel>(KIND_MESSAGING, id) else {
                    return err_tool("not_found", format!("channel '{id}' not found"));
                };
                match send_channel_message(&ch, a.str_or("text", ""), a.str("chat_id"), a.str("secret")) {
                    Ok(res) => ok_json(res, format!("Delivered message to '{}'", ch.name)),
                    Err(e) => {
                        let code = if e.contains("disabled") {
                            "channel_disabled"
                        } else if e.contains("private") || e.contains("loopback") || e.contains("SSRF") {
                            "ssrf_blocked"
                        } else {
                            "delivery_failed"
                        };
                        err_tool(code, e)
                    }
                }
            }
            "delete" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                delete_record_res(&self.suite, KIND_MESSAGING, id, "channel", "messaging_error")
            }
            other => unsupported_action("messaging", other),
        }
    }
}
