// SPDX-License-Identifier: Apache-2.0
//! CLI handlers for `nola channel ...` (Telegram, Feishu/Lark WebSocket, WeChat iLink).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nola_modules::automations_messaging::{
    channel_secret_vault_keys, resolve_channel_secret, spawn_messaging_channel_worker_with_tools,
    CANONICAL_CHANNEL_SECRET_PREFIX, KIND_MESSAGING,
};
use nola_modules::im_gateway::{
    approve_pairing_or_sender, list_pending_pairings, load_im_channel_config,
    save_im_channel_config, weixin_ilink_poll_qr_status, weixin_ilink_start_qr_login,
    ImChannelConfig, DEFAULT_FEISHU_DOMAIN, DEFAULT_LARK_DOMAIN, DEFAULT_WEIXIN_ILINK_BASE,
};
use nola_store::Vault;
use nola_types::{new_id, now_ms, MessagingChannel};
use serde_json::json;

use super::*;

pub(super) fn handle_channel_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    db_path: &Path,
    workspace: &Path,
    args: &[String],
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let channels: Vec<MessagingChannel> = suite
                .list_records(KIND_MESSAGING)
                .unwrap_or_default();
            let vault = Vault::open(default_vault_path(db_path)).ok().map(Arc::new);
            let items: Vec<Value> = channels
                .into_iter()
                .map(|ch| {
                    let cfg = load_im_channel_config(store, &ch.id);
                    let pending = list_pending_pairings(store, &ch.id);
                    let has_secret =
                        resolve_channel_secret(store, vault.as_ref(), &ch.id).is_some();
                    json!({
                        "id": ch.id,
                        "kind": ch.kind,
                        "name": ch.name,
                        "enabled": ch.enabled,
                        "has_secret": has_secret,
                        "open_dm": cfg.open_dm,
                        "allowed_users": cfg.allowed_users,
                        "feishu_app_id": cfg.feishu_app_id,
                        "feishu_domain": cfg.feishu_domain,
                        "weixin_account_id": cfg.weixin_account_id,
                        "pending_pairings": pending,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "channels": items }))
                    .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        Some("add") => handle_channel_add(store, suite, db_path, &args[1..]),
        Some("approve") => {
            let channel_id = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola channel approve <channel_id> <pairing_code|sender_id>")?;
            let code_or_sender = args
                .get(2)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola channel approve <channel_id> <pairing_code|sender_id>")?;
            let sender = approve_pairing_or_sender(store, channel_id, code_or_sender)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "channel_id": channel_id,
                    "approved_sender": sender,
                }))
                .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        Some("remove") | Some("delete") => {
            let channel_id = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola channel remove <channel_id>")?;
            if let Ok(vault) = Vault::open(default_vault_path(db_path)) {
                for key in channel_secret_vault_keys(channel_id) {
                    let _ = vault.delete_secret(&key);
                }
            }
            let deleted = suite
                .delete_record(KIND_MESSAGING, channel_id)
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "deleted": deleted,
                    "id": channel_id,
                }))
                .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        Some("run") | Some("gateway") => {
            let vault = Vault::open(default_vault_path(db_path)).ok().map(Arc::new);
            let shutdown = Arc::new(AtomicBool::new(false));
            let _ = signal_hook::flag::register(
                signal_hook::consts::SIGINT,
                Arc::clone(&shutdown),
            );
            #[cfg(unix)]
            let _ = signal_hook::flag::register(
                signal_hook::consts::SIGTERM,
                Arc::clone(&shutdown),
            );
            let mut worker_cfg = store
                .get_kv("messaging_channel_worker")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({}));
            if let Some(obj) = worker_cfg.as_object_mut() {
                obj.insert("enabled".into(), json!(true));
            }
            let _ = store.set_kv("messaging_channel_worker", &worker_cfg);

            let store_for_route = store.clone();
            let db_dir = db_path.parent().map(Path::to_path_buf);
            let extra_tools: nola_modules::im_gateway::ExtraToolsHook =
                Arc::new(move |st, registry| {
                    let mut img_tool =
                        crate::image_gen_tool::ImageGenerationTool::new(Arc::new(st.clone()));
                    if let Some(ref dir) = db_dir {
                        img_tool = img_tool.with_store_dir(dir.clone());
                    }
                    registry.register(Arc::new(img_tool));
                });
            let handle = spawn_messaging_channel_worker_with_tools(
                store.clone(),
                vault,
                move || {
                    let cfg = load_active_config(&store_for_route);
                    resolve_model_route(&cfg).ok()
                },
                workspace.to_path_buf(),
                Arc::clone(&shutdown),
                Some(extra_tools),
            );

            eprintln!("Nola IM gateway running (Telegram / Feishu WS / WeChat iLink). Press Ctrl+C to stop.");
            while !shutdown.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            let _ = handle.join();
            eprintln!("Nola IM gateway stopped.");
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown channel subcommand '{other}' (expected list|add|approve|remove|run)"
        )),
    }
}

fn handle_channel_add(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    db_path: &Path,
    args: &[String],
) -> Result<u8, String> {
    let kind_raw = args
        .first()
        .map(String::as_str)
        .ok_or("usage: nola channel add <telegram|feishu|lark|weixin> [options]")?;
    let kind = kind_raw.trim().to_ascii_lowercase();
    let mut name: Option<String> = None;
    let mut token: Option<String> = None;
    let mut app_id: Option<String> = None;
    let mut app_secret: Option<String> = None;
    let mut domain: Option<String> = None;
    let mut api_base: Option<String> = None;
    let mut allowed_users: Vec<String> = Vec::new();
    let mut open_dm = false;
    let mut no_poll = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                name = args.get(i).cloned();
            }
            "--token" => {
                i += 1;
                token = args.get(i).cloned();
            }
            "--app-id" => {
                i += 1;
                app_id = args.get(i).cloned();
            }
            "--app-secret" => {
                i += 1;
                app_secret = args.get(i).cloned();
            }
            "--domain" => {
                i += 1;
                domain = args.get(i).cloned();
            }
            "--api-base" | "--base-url" => {
                i += 1;
                api_base = args.get(i).cloned();
            }
            "--allow" => {
                i += 1;
                if let Some(u) = args.get(i).filter(|s| !s.trim().is_empty()) {
                    allowed_users.push(u.trim().to_string());
                }
            }
            "--open-dm" => open_dm = true,
            "--no-poll" => no_poll = true,
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }

    let vault = Vault::open(default_vault_path(db_path)).map_err(|e| e.to_string())?;
    let channel_id = format!("ch_{}", new_id());

    match kind.as_str() {
        "telegram" => {
            let bot_token = token
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola channel add telegram --token <BOT_TOKEN> [--name <NAME>] [--allow <USER_ID>] [--open-dm]")?;
            let ch = MessagingChannel {
                id: channel_id.clone(),
                kind: "telegram".into(),
                name: name.unwrap_or_else(|| "Telegram Bot".into()),
                endpoint: String::new(),
                enabled: true,
                updated_at_ms: now_ms(),
            };
            suite
                .upsert_record(KIND_MESSAGING, &ch.id, &ch)
                .map_err(|e| e.to_string())?;
            vault
                .set_secret(
                    &format!("{CANONICAL_CHANNEL_SECRET_PREFIX}{channel_id}"),
                    bot_token.trim(),
                )
                .map_err(|e| e.to_string())?;
            let cfg = ImChannelConfig {
                allowed_users,
                open_dm,
                telegram_api_base: api_base,
                ..Default::default()
            };
            save_im_channel_config(store, &ch.id, &cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "channel": ch,
                    "open_dm": cfg.open_dm,
                    "allowed_users": cfg.allowed_users,
                }))
                .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        "feishu" | "lark" => {
            let aid = app_id
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola channel add feishu --app-id <APP_ID> --app-secret <APP_SECRET> [--domain <URL>] [--name <NAME>] [--allow <OPEN_ID>] [--open-dm]")?;
            let asec = app_secret
                .filter(|s| !s.trim().is_empty())
                .ok_or("missing --app-secret for Feishu/Lark channel")?;
            let effective_domain = domain.unwrap_or_else(|| {
                if kind == "lark" {
                    DEFAULT_LARK_DOMAIN.into()
                } else {
                    DEFAULT_FEISHU_DOMAIN.into()
                }
            });
            let ch = MessagingChannel {
                id: channel_id.clone(),
                kind: kind.clone(),
                name: name.unwrap_or_else(|| {
                    if kind == "lark" {
                        "Lark Bot".into()
                    } else {
                        "Feishu Bot".into()
                    }
                }),
                endpoint: effective_domain.clone(),
                enabled: true,
                updated_at_ms: now_ms(),
            };
            suite
                .upsert_record(KIND_MESSAGING, &ch.id, &ch)
                .map_err(|e| e.to_string())?;
            vault
                .set_secret(
                    &format!("{CANONICAL_CHANNEL_SECRET_PREFIX}{channel_id}"),
                    asec.trim(),
                )
                .map_err(|e| e.to_string())?;
            let cfg = ImChannelConfig {
                allowed_users,
                open_dm,
                feishu_app_id: Some(aid.trim().to_string()),
                feishu_domain: Some(effective_domain),
                ..Default::default()
            };
            save_im_channel_config(store, &ch.id, &cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "channel": ch,
                    "feishu_app_id": cfg.feishu_app_id,
                    "feishu_domain": cfg.feishu_domain,
                    "open_dm": cfg.open_dm,
                    "allowed_users": cfg.allowed_users,
                }))
                .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        "weixin" | "wechat" => {
            let base = api_base.unwrap_or_else(|| DEFAULT_WEIXIN_ILINK_BASE.into());
            let qr = weixin_ilink_start_qr_login(Some(&base), &[])?;
            let qrcode = qr
                .get("qrcode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let qr_url = qr
                .get("qrcode_img_content")
                .and_then(Value::as_str)
                .unwrap_or("");
            let ch = MessagingChannel {
                id: channel_id.clone(),
                kind: "weixin".into(),
                name: name.unwrap_or_else(|| "WeChat iLink".into()),
                endpoint: base.clone(),
                enabled: false,
                updated_at_ms: now_ms(),
            };
            suite
                .upsert_record(KIND_MESSAGING, &ch.id, &ch)
                .map_err(|e| e.to_string())?;
            let cfg = ImChannelConfig {
                allowed_users,
                open_dm,
                weixin_base_url: Some(base.clone()),
                ..Default::default()
            };
            save_im_channel_config(store, &ch.id, &cfg)?;

            if no_poll {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "channel_id": ch.id,
                        "qrcode": qrcode,
                        "qrcode_img_content": qr_url,
                        "status": "pending_scan",
                    }))
                    .unwrap_or_else(|_| "{}".into())
                );
                return Ok(0);
            }

            eprintln!("Scan this WeChat iLink QR URL with your phone WeChat app:");
            eprintln!("  {qr_url}");
            eprintln!("Waiting for confirmation...");
            let mut poll_base = base;
            for _ in 0..12 {
                let st = weixin_ilink_poll_qr_status(
                    store,
                    Some(&vault),
                    &ch.id,
                    Some(&poll_base),
                    &qrcode,
                )?;
                let status = st.get("status").and_then(Value::as_str).unwrap_or("wait");
                if status == "scaned_but_redirect" {
                    if let Some(host) = st
                        .get("redirect_host")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        poll_base = validate_weixin_redirect_host(host)?;
                    }
                    continue;
                }
                if status == "confirmed" {
                    let mut enabled_ch = ch;
                    enabled_ch.enabled = true;
                    enabled_ch.updated_at_ms = now_ms();
                    suite
                        .upsert_record(KIND_MESSAGING, &enabled_ch.id, &enabled_ch)
                        .map_err(|e| e.to_string())?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": true,
                            "channel": enabled_ch,
                            "login": st,
                        }))
                        .unwrap_or_else(|_| "{}".into())
                    );
                    return Ok(0);
                }
                if status == "expired" {
                    return Err("WeChat QR code expired; run `nola channel add weixin` again".into());
                }
            }
            Err("Timed out waiting for WeChat QR scan confirmation".into())
        }
        other => Err(format!(
            "unsupported channel kind '{other}' (expected telegram|feishu|lark|weixin)"
        )),
    }
}

fn is_public_redirect_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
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
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_redirect_ip(std::net::IpAddr::V4(mapped));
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

fn validate_weixin_redirect_host(raw: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs;

    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('@') {
        return Err("invalid WeChat redirect_host".into());
    }
    let candidate = if let Some((scheme, _)) = trimmed.split_once("://") {
        if !scheme.eq_ignore_ascii_case("https") {
            return Err("WeChat redirect_host must use https://".into());
        }
        trimmed.to_string()
    } else {
        if trimmed.contains('/') || trimmed.contains('?') || trimmed.contains('#') {
            return Err("WeChat redirect_host must not contain path, query, or fragment".into());
        }
        format!("https://{trimmed}")
    };

    let parsed = url::Url::parse(&candidate)
        .map_err(|e| format!("invalid WeChat redirect_host URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("WeChat redirect_host must use https://".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("WeChat redirect_host must not contain credentials".into());
    }
    if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("WeChat redirect_host must not contain path, query, or fragment".into());
    }
    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "WeChat redirect_host missing host".to_string())?;
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Err("WeChat redirect_host must be a domain name".into());
    }
    let allowed_domain = host == "weixin.qq.com"
        || host.ends_with(".weixin.qq.com")
        || host == "qq.com"
        || host.ends_with(".qq.com");
    if !allowed_domain {
        return Err(format!("untrusted WeChat redirect_host '{host}'"));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("WeChat redirect_host DNS lookup failed: {e}"))?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !is_public_redirect_ip(a.ip())) {
        return Err(format!(
            "WeChat redirect_host '{host}' resolved to non-public IP"
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}
