// SPDX-License-Identifier: AGPL-3.0-only
//! Real-protocol end-to-end tests for Nola's native IM Gateway:
//! 1. Telegram long-polling + deny-by-default pairing code gate + streaming editMessageText
//! 2. Feishu official WebSocket (`pbbp2.Frame` over RFC 6455 WS) + instant ACK + CardKit v1 streaming
//! 3. Personal WeChat official Tencent iLink Bot API (QR login -> Vault -> getupdates -> sendmessage with context_token)
//! 4. Real `nola channel` CLI subcommands (`add`, `list`, `approve`, `remove`)

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use nola_engine::ModelCaller;
use nola_modules::automations_messaging::{resolve_channel_secret, KIND_MESSAGING};
use nola_modules::im_gateway::{
    aes128_ecb_pkcs7_decrypt, aes128_ecb_pkcs7_encrypt, approve_pairing_or_sender,
    list_channel_conversation_messages, list_channel_conversations, list_im_available_models,
    list_pending_pairings, load_im_channel_config, poll_telegram_long_once,
    poll_weixin_ilink_once, resolve_im_effective_model_route, run_feishu_ws_session,
    save_im_channel_config, weixin_ilink_poll_qr_status, weixin_ilink_start_qr_login,
    weixin_ilink_start_qr_login_for_channel, FeishuPbFrame, ImChannelConfig, ImGatewaySupervisor,
};
use nola_store::{Store, Vault};
use nola_types::{
    now_ms, MessagingChannel, ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta,
    NormalizedModelResponse, StructuredModelRequest, TokenUsage,
};
use serde_json::{json, Value};

struct StreamingEchoCaller {
    reply: String,
}

impl ModelCaller for StreamingEchoCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        _req: &StructuredModelRequest,
        _stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
        let mid = self.reply.len() / 2;
        let split_at = self.reply.floor_char_boundary(mid);
        let (a, b) = self.reply.split_at(split_at);
        if !a.is_empty() {
            on_delta(ModelStreamDelta::Text(a.to_string()));
        }
        if !b.is_empty() {
            on_delta(ModelStreamDelta::Text(b.to_string()));
        }
        Ok(NormalizedModelResponse {
            content: self.reply.clone(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            response_id: None,
            response_model: None,
            continuation: None,
        })
    }
}

fn test_route() -> ModelRouteConfig {
    ModelRouteConfig {
        data_tier: None, generation: Default::default(),
        connection_id: "test".into(),
        model: "test-im-model".into(),
        protocol: ModelProtocol::OpenAiChat,
        endpoint: "http://127.0.0.1:1/v1".into(),
        api_key: String::new(),
        context_window: 32_768,
        compact_threshold_tokens: None,
        max_output_tokens: Some(1024),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        headers: Default::default(),
        prompt_cache_key: None,
        capabilities: Default::default(),
    }
}

/// Helper: spawn a real tiny_http server backed by a handler closure.
fn spawn_http_server<F>(handler: F) -> (String, Arc<AtomicBool>)
where
    F: Fn(&str, &str, &[(String, String)], &str) -> (u16, String) + Send + Sync + 'static,
{
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind local http server");
    let addr = server.server_addr().to_ip().expect("ip addr");
    let base = format!("http://{addr}");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let method = req.method().as_str().to_string();
            let url = req.url().to_string();
            let headers: Vec<(String, String)> = req
                .headers()
                .iter()
                .map(|h| (h.field.as_str().to_string(), h.value.as_str().to_string()))
                .collect();
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let (status, resp_body) = handler(&method, &url, &headers, &body);
            let resp = tiny_http::Response::from_string(resp_body)
                .with_status_code(status)
                .with_header(
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                );
            let _ = req.respond(resp);
        }
    });
    (base, stop)
}

#[test]
fn telegram_long_poll_pairing_gate_and_streaming_edit_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("tg.db")).unwrap();

    let sent_calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let poll_round = Arc::new(Mutex::new(0usize));
    let calls_c = Arc::clone(&sent_calls);
    let round_c = Arc::clone(&poll_round);

    let (base_url, stop) = spawn_http_server(move |_method, url, _headers, body| {
        if url.contains("/getUpdates") {
            let mut r = round_c.lock().unwrap();
            *r += 1;
            let update_id = *r as i64;
            let payload = json!({
                "ok": true,
                "result": [{
                    "update_id": update_id,
                    "message": {
                        "message_id": 100 + update_id,
                        "from": { "id": 777001, "username": "alice" },
                        "chat": { "id": 777001 },
                        "text": if update_id == 1 { "hi unauthorized" } else { "hi authorized" }
                    }
                }]
            });
            return (200, payload.to_string());
        }
        if url.contains("/sendMessage") {
            let v: Value = serde_json::from_str(body).unwrap_or_default();
            calls_c.lock().unwrap().push(("sendMessage".into(), v));
            return (
                200,
                json!({ "ok": true, "result": { "message_id": 5001 } }).to_string(),
            );
        }
        if url.contains("/editMessageText") {
            let v: Value = serde_json::from_str(body).unwrap_or_default();
            calls_c.lock().unwrap().push(("editMessageText".into(), v));
            return (200, json!({ "ok": true }).to_string());
        }
        (404, json!({ "ok": false }).to_string())
    });

    let ch = MessagingChannel {
        id: "ch_tg_test".into(),
        kind: "telegram".into(),
        name: "TG E2E".into(),
        endpoint: String::new(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            telegram_api_base: Some(base_url),
            open_dm: false,
            ..Default::default()
        },
    )
    .unwrap();

    let caller: Arc<dyn ModelCaller> = Arc::new(StreamingEchoCaller {
        reply: "Telegram streaming reply OK!".into(),
    });

    // Round 1: unauthorized user must receive a pairing code, NOT an agent reply.
    let n1 = poll_telegram_long_once(
        &store,
        Arc::clone(&caller),
        test_route(),
        tmp.path(),
        &ch,
        "TEST_BOT_TOKEN",
        1,
    )
    .unwrap();
    assert_eq!(n1, 1);

    let pending = list_pending_pairings(&store, &ch.id);
    assert_eq!(pending.len(), 1);
    let pairing_code = pending[0].code.clone();
    assert_eq!(pending[0].sender_id, "777001");
    {
        let calls = sent_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "sendMessage");
        assert!(calls[0].1["text"]
            .as_str()
            .unwrap()
            .contains(&pairing_code));
    }

    // Approve pairing code.
    let approved = approve_pairing_or_sender(&store, &ch.id, &pairing_code).unwrap();
    assert_eq!(approved, "777001");
    assert!(list_pending_pairings(&store, &ch.id).is_empty());

    // Round 2: authorized user gets placeholder sendMessage + editMessageText with final reply.
    let n2 = poll_telegram_long_once(
        &store,
        Arc::clone(&caller),
        test_route(),
        tmp.path(),
        &ch,
        "TEST_BOT_TOKEN",
        1,
    )
    .unwrap();
    assert_eq!(n2, 1);

    let calls = sent_calls.lock().unwrap();
    assert!(calls
        .iter()
        .any(|(m, v)| m == "sendMessage" && v["text"] == "⏳ ..."));
    assert!(calls.iter().any(|(m, v)| m == "editMessageText"
        && v["message_id"] == 5001
        && v["text"] == "Telegram streaming reply OK!"));

    stop.store(true, Ordering::Relaxed);
}

#[test]
fn weixin_ilink_qr_login_and_long_poll_context_token_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("wx.db")).unwrap();
    let vault = Vault::open(tmp.path().join("vault.json")).unwrap();

    let sent_msgs: Arc<Mutex<Vec<(Vec<(String, String)>, Value)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let sent_c = Arc::clone(&sent_msgs);

    let (base_url, stop) = spawn_http_server(move |_method, url, headers, body| {
        if url.starts_with("/ilink/bot/get_bot_qrcode") {
            return (
                200,
                json!({
                    "qrcode": "qr_token_abc",
                    "qrcode_img_content": "https://liteapp.weixin.qq.com/q/test_qr"
                })
                .to_string(),
            );
        }
        if url.starts_with("/ilink/bot/get_qrcode_status") {
            return (
                200,
                json!({
                    "status": "confirmed",
                    "bot_token": "ilinkbot_secret_999",
                    "ilink_bot_id": "bot123@im.bot",
                    "ilink_user_id": "owner_u1@im.wechat"
                })
                .to_string(),
            );
        }
        if url == "/ilink/bot/getupdates" {
            return (
                200,
                json!({
                    "ret": 0,
                    "get_updates_buf": "cursor_v2",
                    "longpolling_timeout_ms": 20000,
                    "msgs": [{
                        "from_user_id": "owner_u1@im.wechat",
                        "to_user_id": "bot123@im.bot",
                        "message_type": 1,
                        "message_state": 2,
                        "context_token": "ctx_tok_xyz_789",
                        "item_list": [{
                            "type": 1,
                            "text_item": { "text": "你好微信" }
                        }]
                    }]
                })
                .to_string(),
            );
        }
        if url == "/ilink/bot/sendmessage" {
            let v: Value = serde_json::from_str(body).unwrap_or_default();
            sent_c.lock().unwrap().push((headers.to_vec(), v));
            return (200, json!({ "ret": 0, "message_id": 42 }).to_string());
        }
        (404, "{}".into())
    });

    let ch = MessagingChannel {
        id: "ch_wx_test".into(),
        kind: "weixin".into(),
        name: "WeChat E2E".into(),
        endpoint: base_url.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            weixin_base_url: Some(base_url.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    // 1. Start QR login and poll until confirmed.
    let qr = weixin_ilink_start_qr_login_for_channel(&store, &ch.id, Some(&base_url), &[]).unwrap();
    assert_eq!(qr["qrcode"], "qr_token_abc");
    let st = weixin_ilink_poll_qr_status(
        &store,
        Some(&vault),
        &ch.id,
        Some(&base_url),
        "qr_token_abc",
    )
    .unwrap();
    assert_eq!(st["confirmed"], true);

    // Token must be persisted in Vault and owner auto-added to allowed_users.
    let vault_arc = Arc::new(vault);
    let stored_token = resolve_channel_secret(&store, Some(&vault_arc), &ch.id).unwrap();
    assert_eq!(stored_token, "ilinkbot_secret_999");
    let cfg = load_im_channel_config(&store, &ch.id);
    assert!(cfg.allowed_users.contains(&"owner_u1@im.wechat".to_string()));

    // 2. Run one getupdates long-poll cycle and verify sendmessage carries context_token + headers.
    let caller: Arc<dyn ModelCaller> = Arc::new(StreamingEchoCaller {
        reply: "微信回复成功".into(),
    });
    let (processed, next_ms) = poll_weixin_ilink_once(
        &store,
        caller,
        test_route(),
        tmp.path(),
        &ch,
        &stored_token,
        5_000,
    )
    .unwrap();
    assert_eq!(processed, 1);
    assert_eq!(next_ms, 20_000);

    let sent = sent_msgs.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (hdrs, body) = &sent[0];
    assert!(hdrs
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer ilinkbot_secret_999"));
    assert!(hdrs
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("authorizationtype") && v == "ilink_bot_token"));
    assert!(hdrs
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("x-wechat-uin")));
    assert_eq!(body["msg"]["to_user_id"], "owner_u1@im.wechat");
    assert_eq!(body["msg"]["context_token"], "ctx_tok_xyz_789");
    assert_eq!(body["msg"]["item_list"][0]["text_item"]["text"], "微信回复成功");

    stop.store(true, Ordering::Relaxed);
}

fn ws_server_send_binary(stream: &mut impl Write, payload: &[u8]) {
    let mut frame = Vec::new();
    frame.push(0x82); // FIN + Binary
    let len = payload.len();
    if len < 126 {
        frame.push(len as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    let _ = stream.write_all(&frame);
    let _ = stream.flush();
}

fn ws_server_read_client_binary(stream: &mut impl Read) -> Option<Vec<u8>> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).ok()?;
    let masked = (hdr[1] & 0x80) != 0;
    let mut len = (hdr[1] & 0x7F) as usize;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext).ok()?;
        len = u16::from_be_bytes(ext) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Some(payload)
}

#[test]
fn feishu_official_ws_long_connection_ack_and_cardkit_streaming_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("feishu.db")).unwrap();

    // 1. Spawn real local RFC 6455 WebSocket server speaking Feishu `pbbp2.Frame`.
    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();
    let ack_received = Arc::new(AtomicBool::new(false));
    let ack_c = Arc::clone(&ack_received);

    std::thread::spawn(move || {
        let Ok((mut stream, _)) = ws_listener.accept() else {
            return;
        };
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() {
                return;
            }
            req_buf.push(byte[0]);
        }
        let req_str = String::from_utf8_lossy(&req_buf);
        let ws_key = req_str
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                    .map(|(_, v)| v.trim().to_string())
            })
            .unwrap();
        let accept = BASE64.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();

        // Read client's initial CONTROL ping frame.
        let ping_raw = ws_server_read_client_binary(&mut stream).unwrap();
        let ping_frame = FeishuPbFrame::decode(&ping_raw).unwrap();
        assert_eq!(ping_frame.method, 0);
        assert_eq!(ping_frame.header("type"), Some("ping"));

        // Reply with CONTROL pong frame.
        let pong = FeishuPbFrame {
            seq_id: ping_frame.seq_id,
            service: 42,
            method: 0,
            headers: vec![("type".into(), "pong".into())],
            payload: Some(br#"{"PingInterval":60}"#.to_vec()),
            ..Default::default()
        };
        ws_server_send_binary(&mut stream, &pong.encode());

        // Push a real `im.message.receive_v1` DATA frame.
        let event_payload = json!({
            "header": { "event_type": "im.message.receive_v1" },
            "event": {
                "sender": { "sender_id": { "open_id": "ou_feishu_owner" } },
                "message": {
                    "chat_id": "oc_chat_001",
                    "content": json!({ "text": "飞书长连接测试" }).to_string()
                }
            }
        });
        let data_frame = FeishuPbFrame {
            seq_id: 99,
            log_id: 12345,
            service: 42,
            method: 1,
            headers: vec![("type".into(), "event".into())],
            payload: Some(event_payload.to_string().into_bytes()),
            ..Default::default()
        };
        ws_server_send_binary(&mut stream, &data_frame.encode());

        // Verify client sends immediate ACK frame with {"code":200}.
        if let Some(ack_raw) = ws_server_read_client_binary(&mut stream) {
            if let Ok(ack) = FeishuPbFrame::decode(&ack_raw) {
                let payload_str = String::from_utf8_lossy(ack.payload.as_deref().unwrap_or(&[]));
                if ack.seq_id == 99 && payload_str.contains("\"code\":200") {
                    ack_c.store(true, Ordering::SeqCst);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(800));
    });

    // 2. Spawn Feishu OpenAPI HTTP server for ws/endpoint + tenant_access_token + CardKit v1.
    let api_calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let api_c = Arc::clone(&api_calls);
    let card_finished = Arc::new(AtomicBool::new(false));
    let card_fin_c = Arc::clone(&card_finished);

    let (domain, stop_http) = spawn_http_server(move |method, url, _headers, body| {
        let v: Value = serde_json::from_str(body).unwrap_or_default();
        api_c.lock().unwrap().push((format!("{method} {url}"), v.clone()));
        if url == "/callback/ws/endpoint" {
            return (
                200,
                json!({
                    "code": 0,
                    "data": {
                        "URL": format!("ws://127.0.0.1:{ws_port}/ws?service_id=42"),
                        "ClientConfig": { "PingInterval": 60 }
                    }
                })
                .to_string(),
            );
        }
        if url == "/open-apis/auth/v3/tenant_access_token/internal" {
            return (
                200,
                json!({ "code": 0, "tenant_access_token": "t-feishu-token-123" }).to_string(),
            );
        }
        if url == "/open-apis/cardkit/v1/cards" {
            return (
                200,
                json!({ "code": 0, "data": { "card_id": "card_stream_001" } }).to_string(),
            );
        }
        if url.starts_with("/open-apis/im/v1/messages") {
            return (200, json!({ "code": 0 }).to_string());
        }
        if url.contains("/cardkit/v1/cards/card_stream_001/elements/") {
            return (200, json!({ "code": 0 }).to_string());
        }
        if url.contains("/cardkit/v1/cards/card_stream_001/settings") {
            card_fin_c.store(true, Ordering::SeqCst);
            return (200, json!({ "code": 0 }).to_string());
        }
        (404, json!({ "code": 404 }).to_string())
    });

    let ch = MessagingChannel {
        id: "ch_feishu_test".into(),
        kind: "feishu".into(),
        name: "Feishu E2E".into(),
        endpoint: domain.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["ou_feishu_owner".into()],
            feishu_app_id: Some("cli_test_app".into()),
            feishu_domain: Some(domain.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_c = Arc::clone(&shutdown);
    let card_fin_wait = Arc::clone(&card_finished);
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !card_fin_wait.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        shutdown_c.store(true, Ordering::Relaxed);
    });

    let caller: Arc<dyn ModelCaller> = Arc::new(StreamingEchoCaller {
        reply: "飞书 CardKit 流式卡片回复成功！".into(),
    });
    let _ = run_feishu_ws_session(
        &store,
        caller,
        test_route(),
        tmp.path(),
        &ch,
        "cli_test_app",
        "sec_test_app",
        &domain,
        &shutdown,
    );

    assert!(
        ack_received.load(Ordering::SeqCst),
        "expected Feishu WS client to send immediate code=200 ACK frame"
    );
    assert!(
        card_finished.load(Ordering::SeqCst),
        "expected Feishu CardKit streaming card to finalize streaming_mode=false"
    );
    let calls = api_calls.lock().unwrap();
    assert!(calls.iter().any(|(req, body)| {
        req.contains("/cardkit/v1/cards/card_stream_001/elements/markdown_1/content")
            && body["content"] == "飞书 CardKit 流式卡片回复成功！"
    }));

    stop_http.store(true, Ordering::Relaxed);
}

#[test]
fn cli_channel_add_list_approve_remove_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("cli-ch.db");
    let bin = env!("CARGO_BIN_EXE_nola");

    // Add Telegram channel
    let out_tg = Command::new(bin)
        .args([
            "--db",
            db.to_str().unwrap(),
            "channel",
            "add",
            "telegram",
            "--token",
            "123:ABC",
            "--name",
            "MyTG",
            "--allow",
            "42",
        ])
        .output()
        .expect("run nola channel add telegram");
    assert!(
        out_tg.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_tg.stderr)
    );
    let tg_json: Value = serde_json::from_slice(&out_tg.stdout).unwrap();
    let tg_id = tg_json["channel"]["id"].as_str().unwrap().to_string();

    // Add Feishu channel
    let out_fs = Command::new(bin)
        .args([
            "--db",
            db.to_str().unwrap(),
            "channel",
            "add",
            "feishu",
            "--app-id",
            "cli_123",
            "--app-secret",
            "sec_456",
            "--name",
            "MyFeishu",
        ])
        .output()
        .expect("run nola channel add feishu");
    assert!(
        out_fs.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_fs.stderr)
    );
    let fs_json: Value = serde_json::from_slice(&out_fs.stdout).unwrap();
    let fs_id = fs_json["channel"]["id"].as_str().unwrap().to_string();

    // Approve a sender on Feishu channel
    let out_app = Command::new(bin)
        .args([
            "--db",
            db.to_str().unwrap(),
            "channel",
            "approve",
            &fs_id,
            "ou_user_99",
        ])
        .output()
        .expect("run nola channel approve");
    assert!(out_app.status.success());

    // List channels and verify both appear with secrets & allowlists
    let out_list = Command::new(bin)
        .args(["--db", db.to_str().unwrap(), "channel", "list"])
        .output()
        .expect("run nola channel list");
    assert!(out_list.status.success());
    let list_json: Value = serde_json::from_slice(&out_list.stdout).unwrap();
    let arr = list_json["channels"].as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert!(arr
        .iter()
        .any(|c| c["id"] == tg_id && c["has_secret"] == true));
    assert!(arr
        .iter()
        .any(|c| c["id"] == fs_id && c["feishu_app_id"] == "cli_123" && c["allowed_users"][0] == "ou_user_99"));

    // Remove Telegram channel
    let out_rm = Command::new(bin)
        .args(["--db", db.to_str().unwrap(), "channel", "remove", &tg_id])
        .output()
        .expect("run nola channel remove");
    assert!(out_rm.status.success());
}

#[test]
fn im_slash_commands_session_and_workspace_switching_e2e() {
    use nola_modules::im_gateway::{resolve_im_thread_binding, run_im_agent_turn};

    let tmp = tempfile::tempdir().unwrap();
    let alt_ws = tmp.path().join("project_alpha");
    std::fs::create_dir_all(&alt_ws).unwrap();
    let store = Store::open(&tmp.path().join("im-slash.db")).unwrap();

    // Seed an existing desktop/CLI session so IM can list & attach to it.
    let desktop_sess = nola_types::Session {
        id: "sess_desktop_998877".into(),
        title: "重构渲染引擎".into(),
        workspace_root: alt_ws.to_string_lossy().into_owned(),
        model_connection: None,
        model_id: None,
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
    };
    store.upsert_session(&desktop_sess).unwrap();

    let ch = MessagingChannel {
        id: "ch_slash".into(),
        kind: "feishu".into(),
        name: "Feishu Slash".into(),
        endpoint: String::new(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    let caller: Arc<dyn ModelCaller> = Arc::new(StreamingEchoCaller {
        reply: "ACK".into(),
    });

    // 1. /help and / default to zh-Hans on Feishu/Weixin and expose /model + /lang
    let help = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/help", |_| {}).unwrap();
    assert!(help.contains("/new") && help.contains("/resume [id]") && !help.contains("/sessions") && help.contains("/workspace") && help.contains("/model") && help.contains("/lang"));
    let bare = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/", |_| {}).unwrap();
    assert_eq!(bare, help);

    // A Bot shows only what it may use, as in the apps, and no sensitive memory.
    let skill = tmp.path().join(".nola/skills/pack");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: packing\ndescription: Packs releases\n---\nDo it.\n").unwrap();
    let skills = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/skills", |_| {}).unwrap();
    assert!(skills.contains("• packing") && skills.contains("Packs releases"), "{skills}");
    use nola_modules::MemorySensitivity::{Normal, Sensitive};
    for (id, title, sensitivity) in [("open", "Release day", Normal), ("pin", "Door pin", Sensitive)] {
        nola_modules::save_memory_v2(&store, nola_types::MemoryItem {
            id: id.into(), namespace: "default".into(), title: title.into(), content: "Friday".into(),
            tags: Vec::new(), created_at_ms: 1, updated_at_ms: 1,
        }, nola_modules::MemoryMetadata { sensitivity, ..Default::default() }).unwrap();
    }
    let memory = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/memory", |_| {}).unwrap();
    assert!(memory.contains("Release day") && !memory.contains("Door pin"), "{memory}");
    let goals = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/goals", |_| {}).unwrap();
    assert!(goals.contains("暂无自主目标"), "{goals}");

    // 1b. /model displays active model
    let model_info = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/model", |_| {}).unwrap();
    assert!(model_info.contains(&test_route().model));

    // 2. /sessions lists the desktop session
    let list = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/sessions", |_| {}).unwrap();
    assert!(list.contains("sess_desktop") && list.contains("重构渲染引擎"));

    // 3. /resume with a prefix switches both session and workspace, also under its old name
    let used = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/use sess_desktop", |_| {}).unwrap();
    assert!(used.contains("sess_desktop_998877"));
    let (sid, ws) = resolve_im_thread_binding(&store, &ch.id, "chat1", tmp.path());
    assert_eq!(sid, "sess_desktop_998877");
    assert_eq!(ws, alt_ws);

    // 4. /lang en switches thread locale to English, then /new starts a fresh session while keeping workspace
    let lang_out = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/lang en", |_| {}).unwrap();
    assert!(lang_out.contains("English") || lang_out.contains("en"));
    let fresh = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/new", |_| {}).unwrap();
    assert!(fresh.contains("Started new session:"));
    let (sid2, ws2) = resolve_im_thread_binding(&store, &ch.id, "chat1", tmp.path());
    assert_ne!(sid2, "sess_desktop_998877");
    assert_eq!(ws2, alt_ws);

    // 5. /workspace switches directory explicitly
    let ws_out = run_im_agent_turn(
        &store,
        Arc::clone(&caller),
        test_route(),
        tmp.path(),
        &ch,
        "chat1",
        "u1",
        &format!("/workspace {}", tmp.path().display()),
        |_| {},
    )
    .unwrap();
    assert!(ws_out.contains("Switched workspace to:"));
}

struct MediaCapturingCaller {
    seen_mimes: Arc<Mutex<Vec<String>>>,
}

impl ModelCaller for MediaCapturingCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
        let mut mimes = self.seen_mimes.lock().unwrap();
        for msg in &req.history {
            if let nola_types::HistoryMessage::User { media, .. } = msg {
                for att in media {
                    mimes.push(att.mime_type.clone());
                }
            }
        }
        let reply = format!("Received {} image(s).", mimes.len());
        on_delta(ModelStreamDelta::Text(reply.clone()));
        Ok(NormalizedModelResponse {
            content: reply,
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            response_id: None,
            response_model: None,
            continuation: None,
        })
    }
}

#[test]
fn telegram_inbound_photo_multimodal_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("tg-img.db")).unwrap();

    // Minimal valid PNG header bytes.
    let png_bytes: &'static [u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01";

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let sent_texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_c = Arc::clone(&sent_texts);

    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let url = req.url().to_string();
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            if url.contains("/getUpdates") {
                let payload = json!({
                    "ok": true,
                    "result": [{
                        "update_id": 10,
                        "message": {
                            "message_id": 200,
                            "from": { "id": 9001 },
                            "chat": { "id": 9001 },
                            "caption": "看看这张图",
                            "photo": [{ "file_id": "photo_small" }, { "file_id": "photo_hd_1" }]
                        }
                    }]
                });
                let _ = req.respond(tiny_http::Response::from_string(payload.to_string()));
            } else if url.contains("/getFile") {
                let payload = json!({
                    "ok": true,
                    "result": { "file_path": "photos/demo.png" }
                });
                let _ = req.respond(tiny_http::Response::from_string(payload.to_string()));
            } else if url.contains("/file/botTEST_IMG_TOKEN/photos/demo.png") {
                let _ = req.respond(tiny_http::Response::from_data(png_bytes.to_vec()));
            } else if url.contains("/sendMessage") {
                let v: Value = serde_json::from_str(&body).unwrap_or_default();
                if let Some(t) = v["text"].as_str() {
                    sent_c.lock().unwrap().push(t.to_string());
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "message_id": 888 } }).to_string(),
                ));
            } else if url.contains("/editMessageText") {
                let v: Value = serde_json::from_str(&body).unwrap_or_default();
                if let Some(t) = v["text"].as_str() {
                    sent_c.lock().unwrap().push(t.to_string());
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true }).to_string(),
                ));
            } else {
                let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
            }
        }
    });

    let ch = MessagingChannel {
        id: "ch_tg_img".into(),
        kind: "telegram".into(),
        name: "TG Photo".into(),
        endpoint: String::new(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["9001".into()],
            telegram_api_base: Some(base_url),
            ..Default::default()
        },
    )
    .unwrap();

    let seen_mimes = Arc::new(Mutex::new(Vec::new()));
    let caller: Arc<dyn ModelCaller> = Arc::new(MediaCapturingCaller {
        seen_mimes: Arc::clone(&seen_mimes),
    });
    let mut route = test_route();
    route.capabilities.image_input = true;

    let n = poll_telegram_long_once(
        &store,
        caller,
        route,
        tmp.path(),
        &ch,
        "TEST_IMG_TOKEN",
        1,
    )
    .unwrap();
    assert_eq!(n, 1);
    assert_eq!(seen_mimes.lock().unwrap().as_slice(), &["image/png"]);
    assert!(sent_texts
        .lock()
        .unwrap()
        .iter()
        .any(|t| t.contains("Received 1 image(s).")));

    stop.store(true, Ordering::Relaxed);
}

struct BidirectionalImageCaller {
    seen_inbound_bytes: Arc<Mutex<Vec<Vec<u8>>>>,
    call_count: Arc<Mutex<usize>>,
    outbound_path: std::path::PathBuf,
    outbound_png: Vec<u8>,
    reply_prefix: String,
}

impl ModelCaller for BidirectionalImageCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
        *self.call_count.lock().unwrap() += 1;
        let mut seen = self.seen_inbound_bytes.lock().unwrap();
        for msg in &req.history {
            if let nola_types::HistoryMessage::User { media, .. } = msg {
                for att in media {
                    if let Ok(raw) = BASE64.decode(&att.bytes_base64) {
                        seen.push(raw);
                    }
                }
            }
        }
        if let Some(parent) = self.outbound_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&self.outbound_path, &self.outbound_png).expect("write outbound png");
        let fname = self
            .outbound_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("generated.png");
        let reply = format!("{} ![result]({})", self.reply_prefix, fname);
        on_delta(ModelStreamDelta::Text(reply.clone()));
        Ok(NormalizedModelResponse {
            content: reply,
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            response_id: None,
            response_model: None,
            continuation: None,
        })
    }
}

fn sample_png_bytes(tag: u8) -> Vec<u8> {
    vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, tag,
    ]
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn telegram_bidirectional_image_and_invalid_payload_rejection_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("tg-bidir.db")).unwrap();
    let inbound_png = sample_png_bytes(0x11);
    let outbound_png = sample_png_bytes(0x22);

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);

    let poll_round = Arc::new(Mutex::new(0usize));
    let round_c = Arc::clone(&poll_round);
    let send_photo_bodies: Arc<Mutex<Vec<(String, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let photo_c = Arc::clone(&send_photo_bodies);
    let send_msg_texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let msg_c = Arc::clone(&send_msg_texts);
    let in_png_c = inbound_png.clone();
    let outbound_mp4 = [&[0, 0, 0, 24][..], b"ftypisom\0\0\x02\0isommp41", &[7; 200]].concat();
    std::fs::write(tmp.path().join("clip.mp4"), &outbound_mp4).unwrap();
    let send_video_bodies: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let video_c = Arc::clone(&send_video_bodies);
    let edits: Arc<Mutex<Vec<Value>>> = Arc::default();
    let edit_c = Arc::clone(&edits);

    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let url = req.url().to_string();
            let content_type = req
                .headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.as_str().to_string())
                .unwrap_or_default();
            let mut raw = Vec::new();
            let _ = req.as_reader().read_to_end(&mut raw);

            if url.contains("/getUpdates") {
                let mut r = round_c.lock().unwrap();
                *r += 1;
                let payload = if *r == 1 {
                    json!({
                        "ok": true,
                        "result": [{
                            "update_id": 101,
                            "message": {
                                "message_id": 501,
                                "from": { "id": 8801 },
                                "chat": { "id": 8801 },
                                "caption": "analyze doc png",
                                "document": {
                                    "file_id": "doc_png_1",
                                    "mime_type": "image/png"
                                }
                            }
                        }]
                    })
                } else {
                    json!({
                        "ok": true,
                        "result": [{
                            "update_id": 102,
                            "message": {
                                "message_id": 502,
                                "from": { "id": 8801 },
                                "chat": { "id": 8801 },
                                "photo": [{ "file_id": "bad_html_photo" }]
                            }
                        }]
                    })
                };
                let _ = req.respond(tiny_http::Response::from_string(payload.to_string()));
            } else if url.contains("/getFile?file_id=doc_png_1") {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "file_path": "documents/in.png" } }).to_string(),
                ));
            } else if url.contains("/getFile?file_id=bad_html_photo") {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "file_path": "photos/error.html" } })
                        .to_string(),
                ));
            } else if url.contains("/file/botTG_BIDIR_TOK/documents/in.png") {
                let _ = req.respond(tiny_http::Response::from_data(in_png_c.clone()));
            } else if url.contains("/file/botTG_BIDIR_TOK/photos/error.html") {
                let _ = req.respond(tiny_http::Response::from_string(
                    "<html><body>403 Forbidden</body></html>",
                ));
            } else if url.contains("/sendPhoto") {
                photo_c.lock().unwrap().push((content_type, raw));
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "message_id": 901 } }).to_string(),
                ));
            } else if url.contains("/sendVideo") {
                video_c.lock().unwrap().push(raw);
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "message_id": 902 } }).to_string(),
                ));
            } else if url.contains("/sendMessage") {
                if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                    if let Some(t) = v["text"].as_str() {
                        msg_c.lock().unwrap().push(t.to_string());
                    }
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": true, "result": { "message_id": 900 } }).to_string(),
                ));
            } else if url.contains("/editMessageText") {
                edit_c.lock().unwrap().push(serde_json::from_slice::<Value>(&raw).unwrap());
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ok": false, "error_code": 400, "description": "Bad Request: message is not modified: specified new message content and reply markup are exactly the same" }).to_string(),
                ).with_status_code(400));
            } else {
                let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
            }
        }
    });

    let ch = MessagingChannel {
        id: "ch_tg_bidir".into(),
        kind: "telegram".into(),
        name: "TG Bidir".into(),
        endpoint: String::new(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["8801".into()],
            telegram_api_base: Some(base_url),
            ..Default::default()
        },
    )
    .unwrap();

    let seen_bytes = Arc::new(Mutex::new(Vec::new()));
    let call_count = Arc::new(Mutex::new(0usize));
    let caller: Arc<dyn ModelCaller> = Arc::new(BidirectionalImageCaller {
        seen_inbound_bytes: Arc::clone(&seen_bytes),
        call_count: Arc::clone(&call_count),
        outbound_path: tmp.path().join("tg_out.png"),
        outbound_png: outbound_png.clone(),
        reply_prefix: "Here is your **clip**: ![clip](clip.mp4)\n\nHere is your generated image:".into(),
    });
    let mut route = test_route();
    route.capabilities.image_input = true;

    // Round 1: valid inbound document image + outbound image via sendPhoto
    let n1 = poll_telegram_long_once(
        &store,
        Arc::clone(&caller),
        route.clone(),
        tmp.path(),
        &ch,
        "TG_BIDIR_TOK",
        1,
    )
    .unwrap();
    assert_eq!(n1, 1);
    assert_eq!(*call_count.lock().unwrap(), 1);
    assert_eq!(seen_bytes.lock().unwrap().as_slice(), &[inbound_png.clone()]);

    let photos = send_photo_bodies.lock().unwrap();
    assert_eq!(photos.len(), 1, "expected exactly 1 Telegram sendPhoto call");
    assert!(photos[0].0.starts_with("multipart/form-data; boundary="));
    assert!(contains_subslice(&photos[0].1, b"name=\"chat_id\"\r\n\r\n8801"));
    assert!(contains_subslice(&photos[0].1, &outbound_png));
    let videos = send_video_bodies.lock().unwrap();
    assert_eq!(videos.len(), 1, "expected exactly 1 Telegram sendVideo call");
    assert!(contains_subslice(&videos[0], &outbound_mp4) && contains_subslice(&videos[0], b"filename=\"clip.mp4\""));
    // Telegram refuses an edit that changes nothing. The text stays formatted, and is not sent again.
    let edits = edits.lock().unwrap();
    assert!(!edits.is_empty() && edits.iter().all(|edit| edit["parse_mode"] == "HTML" && edit["text"].as_str().unwrap().contains("<b>clip</b>")), "{edits:#?}");
    assert_eq!(send_msg_texts.lock().unwrap().as_slice(), ["⏳ ..."]);

    // Verify channel history exposes both inbound & outbound attachments
    let convs = list_channel_conversations(&store, &ch.id, 10).unwrap();
    assert_eq!(convs.len(), 1);
    let msgs = list_channel_conversation_messages(&store, &ch.id, &convs[0].session_id, 20).unwrap();
    assert!(msgs
        .iter()
        .any(|m| m.direction == "inbound" && m.attachments.len() == 1 && m.attachments[0].mime_type == "image/png"));
    assert!(msgs
        .iter()
        .any(|m| m.direction == "outbound" && m.attachments.iter().map(|file| file.filename.as_str()).collect::<Vec<_>>() == ["tg_out.png", "clip.mp4"]));

    // Round 2: HTTP 200 HTML payload must be rejected by sniff_image_mime without invoking LLM!
    let n2 = poll_telegram_long_once(
        &store,
        Arc::clone(&caller),
        route,
        tmp.path(),
        &ch,
        "TG_BIDIR_TOK",
        1,
    )
    .unwrap();
    assert_eq!(n2, 1);
    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "HTML error payload must NOT trigger an empty-text LLM turn"
    );
    assert!(
        send_msg_texts.lock().unwrap().iter().any(|t| {
            t.contains("Could not download or decode the image")
                || t.contains("未能下载或解析这张图片")
        }),
        "expected localized download-failure notice to be sent to Telegram"
    );

    stop.store(true, Ordering::Relaxed);
}

#[test]
fn feishu_bidirectional_post_and_outbound_image_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("feishu-bidir.db")).unwrap();
    let inbound_png = sample_png_bytes(0x33);
    let outbound_png = sample_png_bytes(0x44);

    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();

    std::thread::spawn(move || {
        let Ok((mut stream, _)) = ws_listener.accept() else {
            return;
        };
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() {
                return;
            }
            req_buf.push(byte[0]);
        }
        let req_str = String::from_utf8_lossy(&req_buf);
        let ws_key = req_str
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                    .map(|(_, v)| v.trim().to_string())
            })
            .unwrap();
        let accept = BASE64.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();

        let ping_raw = ws_server_read_client_binary(&mut stream).unwrap();
        let ping_frame = FeishuPbFrame::decode(&ping_raw).unwrap();
        let pong = FeishuPbFrame {
            seq_id: ping_frame.seq_id,
            service: 55,
            method: 0,
            headers: vec![("type".into(), "pong".into())],
            payload: Some(br#"{"PingInterval":60}"#.to_vec()),
            ..Default::default()
        };
        ws_server_send_binary(&mut stream, &pong.encode());

        let post_content = json!({
            "zh_cn": {
                "title": "设计评审",
                "content": [
                    [
                        { "tag": "text", "text": "请查看附图" },
                        { "tag": "img", "image_key": "img_post_key_01" }
                    ]
                ]
            }
        });
        let event_payload = json!({
            "header": { "event_type": "im.message.receive_v1" },
            "event": {
                "sender": { "sender_id": { "open_id": "ou_post_owner" } },
                "message": {
                    "message_id": "om_post_msg_1",
                    "message_type": "post",
                    "chat_id": "oc_post_chat_1",
                    "content": post_content.to_string()
                }
            }
        });
        let data_frame = FeishuPbFrame {
            seq_id: 201,
            log_id: 55555,
            service: 55,
            method: 1,
            headers: vec![("type".into(), "event".into())],
            payload: Some(event_payload.to_string().into_bytes()),
            ..Default::default()
        };
        ws_server_send_binary(&mut stream, &data_frame.encode());
        let _ = ws_server_read_client_binary(&mut stream);
        std::thread::sleep(Duration::from_millis(1200));
    });

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let domain = format!("http://{}", server.server_addr().to_ip().unwrap());
    let stop_http = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop_http);

    let resource_fetched = Arc::new(AtomicBool::new(false));
    let res_c = Arc::clone(&resource_fetched);
    let uploaded_images: Arc<Mutex<Vec<(String, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let up_c = Arc::clone(&uploaded_images);
    let sent_image_msgs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let img_msg_c = Arc::clone(&sent_image_msgs);
    let done_flag = Arc::new(AtomicBool::new(false));
    let done_c = Arc::clone(&done_flag);
    let in_png_c = inbound_png.clone();

    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let url = req.url().to_string();
            let content_type = req
                .headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.as_str().to_string())
                .unwrap_or_default();
            let mut raw = Vec::new();
            let _ = req.as_reader().read_to_end(&mut raw);

            if url == "/callback/ws/endpoint" {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({
                        "code": 0,
                        "data": {
                            "URL": format!("ws://127.0.0.1:{ws_port}/ws?service_id=55"),
                            "ClientConfig": { "PingInterval": 60 }
                        }
                    })
                    .to_string(),
                ));
            } else if url == "/open-apis/auth/v3/tenant_access_token/internal" {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "code": 0, "tenant_access_token": "t-feishu-bidir" }).to_string(),
                ));
            } else if url == "/open-apis/im/v1/messages/om_post_msg_1/resources/img_post_key_01?type=image"
            {
                res_c.store(true, Ordering::SeqCst);
                let _ = req.respond(tiny_http::Response::from_data(in_png_c.clone()));
            } else if url == "/open-apis/cardkit/v1/cards" {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "code": 0, "data": { "card_id": "card_bidir_1" } }).to_string(),
                ));
            } else if url.contains("/cardkit/v1/cards/card_bidir_1/") {
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "code": 0 }).to_string(),
                ));
            } else if url == "/open-apis/im/v1/images" {
                up_c.lock().unwrap().push((content_type, raw));
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "code": 0, "data": { "image_key": "img_uploaded_key_99" } })
                        .to_string(),
                ));
            } else if url.starts_with("/open-apis/im/v1/messages") {
                if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                    if v["msg_type"] == "image" {
                        img_msg_c.lock().unwrap().push(v);
                        done_c.store(true, Ordering::SeqCst);
                    }
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "code": 0 }).to_string(),
                ));
            } else {
                let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
            }
        }
    });

    let ch = MessagingChannel {
        id: "ch_feishu_bidir".into(),
        kind: "feishu".into(),
        name: "Feishu Bidir".into(),
        endpoint: domain.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["ou_post_owner".into()],
            feishu_app_id: Some("cli_bidir".into()),
            feishu_domain: Some(domain.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_c = Arc::clone(&shutdown);
    let done_wait = Arc::clone(&done_flag);
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !done_wait.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        shutdown_c.store(true, Ordering::Relaxed);
    });

    let seen_bytes = Arc::new(Mutex::new(Vec::new()));
    let call_count = Arc::new(Mutex::new(0usize));
    let caller: Arc<dyn ModelCaller> = Arc::new(BidirectionalImageCaller {
        seen_inbound_bytes: Arc::clone(&seen_bytes),
        call_count: Arc::clone(&call_count),
        outbound_path: tmp.path().join("feishu_out.png"),
        outbound_png: outbound_png.clone(),
        reply_prefix: "飞书处理完成".into(),
    });
    let mut route = test_route();
    route.capabilities.image_input = true;

    let _ = run_feishu_ws_session(
        &store,
        caller,
        route,
        tmp.path(),
        &ch,
        "cli_bidir",
        "sec_bidir",
        &domain,
        &shutdown,
    );

    assert!(
        resource_fetched.load(Ordering::SeqCst),
        "expected Feishu post img resource download"
    );
    assert_eq!(seen_bytes.lock().unwrap().as_slice(), &[inbound_png]);

    let ups = uploaded_images.lock().unwrap();
    assert_eq!(ups.len(), 1, "expected 1 POST /open-apis/im/v1/images upload");
    assert!(ups[0].0.starts_with("multipart/form-data; boundary="));
    assert!(contains_subslice(&ups[0].1, b"name=\"image_type\"\r\n\r\nmessage"));
    assert!(contains_subslice(&ups[0].1, &outbound_png));

    let img_msgs = sent_image_msgs.lock().unwrap();
    assert_eq!(img_msgs.len(), 1, "expected 1 Feishu image message send");
    assert_eq!(img_msgs[0]["receive_id"], "oc_post_chat_1");
    assert!(img_msgs[0]["content"]
        .as_str()
        .unwrap_or("")
        .contains("img_uploaded_key_99"));

    let convs = list_channel_conversations(&store, &ch.id, 10).unwrap();
    assert_eq!(convs.len(), 1);
    let msgs = list_channel_conversation_messages(&store, &ch.id, &convs[0].session_id, 20).unwrap();
    assert!(msgs
        .iter()
        .any(|m| m.direction == "inbound" && m.attachments.len() == 1 && m.attachments[0].mime_type == "image/png"));
    assert!(msgs
        .iter()
        .any(|m| m.direction == "outbound" && m.attachments.len() == 1 && m.attachments[0].filename == "feishu_out.png"));

    stop_http.store(true, Ordering::Relaxed);
}

#[test]
fn weixin_ilink_bidirectional_encrypted_image_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("wx-bidir.db")).unwrap();

    let inbound_png = sample_png_bytes(0x55);
    let outbound_png = sample_png_bytes(0x66);
    let inbound_key: [u8; 16] = [
        0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed, 0xfe,
        0x0f,
    ];
    let inbound_cipher = aes128_ecb_pkcs7_encrypt(&inbound_png, &inbound_key);
    let inbound_key_b64 = BASE64.encode(inbound_key);

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);

    let upload_aeskey_hex: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let up_key_c = Arc::clone(&upload_aeskey_hex);
    let uploaded_cipher: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
    let up_buf_c = Arc::clone(&uploaded_cipher);
    let sent_msgs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_c = Arc::clone(&sent_msgs);
    let in_cipher_c = inbound_cipher.clone();
    let in_key_b64_c = inbound_key_b64.clone();

    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let url = req.url().to_string();
            let mut raw = Vec::new();
            let _ = req.as_reader().read_to_end(&mut raw);

            if url == "/ilink/bot/getupdates" {
                let payload = json!({
                    "ret": 0,
                    "get_updates_buf": "buf_img_1",
                    "longpolling_timeout_ms": 15000,
                    "msgs": [{
                        "from_user_id": "wx_owner@im.wechat",
                        "message_type": 1,
                        "context_token": "ctx_img_tok_42",
                        "item_list": [{
                            "type": 2,
                            "image_item": {
                                "media": {
                                    "encrypt_query_param": "enc_dl_param_abc",
                                    "aes_key": in_key_b64_c
                                }
                            }
                        }]
                    }]
                });
                let _ = req.respond(tiny_http::Response::from_string(payload.to_string()));
            } else if url.starts_with("/download?encrypted_query_param=enc_dl_param_abc") {
                let _ = req.respond(tiny_http::Response::from_data(in_cipher_c.clone()));
            } else if url == "/ilink/bot/getuploadurl" {
                if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                    if let Some(k) = v["aeskey"].as_str() {
                        *up_key_c.lock().unwrap() = Some(k.to_string());
                    }
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({
                        "ret": 0,
                        "upload_param": "up_param_initial"
                    })
                    .to_string(),
                ));
            } else if url.starts_with("/upload?") {
                *up_buf_c.lock().unwrap() = Some(raw);
                let resp = tiny_http::Response::from_string("{}").with_header(
                    tiny_http::Header::from_bytes("x-encrypted-param", "cdn_final_enc_param_777")
                        .unwrap(),
                );
                let _ = req.respond(resp);
            } else if url == "/ilink/bot/sendmessage" {
                if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                    sent_c.lock().unwrap().push(v);
                }
                let _ = req.respond(tiny_http::Response::from_string(
                    json!({ "ret": 0, "message_id": 700 }).to_string(),
                ));
            } else {
                let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
            }
        }
    });

    let ch = MessagingChannel {
        id: "ch_wx_bidir".into(),
        kind: "weixin".into(),
        name: "WeChat Bidir".into(),
        endpoint: base_url.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["wx_owner@im.wechat".into()],
            weixin_base_url: Some(base_url),
            ..Default::default()
        },
    )
    .unwrap();

    let seen_bytes = Arc::new(Mutex::new(Vec::new()));
    let call_count = Arc::new(Mutex::new(0usize));
    let caller: Arc<dyn ModelCaller> = Arc::new(BidirectionalImageCaller {
        seen_inbound_bytes: Arc::clone(&seen_bytes),
        call_count: Arc::clone(&call_count),
        outbound_path: tmp.path().join("wx_out.png"),
        outbound_png: outbound_png.clone(),
        reply_prefix: "微信图片已生成".into(),
    });
    let mut route = test_route();
    route.capabilities.image_input = true;

    let (processed, _) = poll_weixin_ilink_once(
        &store,
        caller,
        route,
        tmp.path(),
        &ch,
        "wx_bot_secret",
        5_000,
    )
    .unwrap();
    assert_eq!(processed, 1);

    // Inbound AES-128-ECB decryption delivered exact PNG bytes to ModelCaller
    assert_eq!(seen_bytes.lock().unwrap().as_slice(), &[inbound_png]);

    // Outbound AES-128-ECB encryption uploaded to CDN decrypts back to exact outbound PNG
    let up_key_hex = upload_aeskey_hex
        .lock()
        .unwrap()
        .clone()
        .expect("getuploadurl must send aeskey");
    let up_key_bytes = hex::decode(&up_key_hex).unwrap();
    let mut up_key = [0u8; 16];
    up_key.copy_from_slice(&up_key_bytes);
    let cipher_sent = uploaded_cipher
        .lock()
        .unwrap()
        .clone()
        .expect("CDN upload must send encrypted bytes");
    let decrypted_out = aes128_ecb_pkcs7_decrypt(&cipher_sent, &up_key).unwrap();
    assert_eq!(decrypted_out, outbound_png);

    // sendmessage sent both text reply and type=2 image_item with context_token + x-encrypted-param
    let msgs = sent_msgs.lock().unwrap();
    assert_eq!(msgs.len(), 2, "expected 1 text sendmessage + 1 image sendmessage");
    let img_msg = &msgs[1]["msg"];
    assert_eq!(img_msg["context_token"], "ctx_img_tok_42");
    assert_eq!(img_msg["item_list"][0]["type"], 2);
    assert_eq!(
        img_msg["item_list"][0]["image_item"]["media"]["encrypt_query_param"],
        "cdn_final_enc_param_777"
    );

    // Channel history exposes both inbound & outbound attachments
    let convs = list_channel_conversations(&store, &ch.id, 10).unwrap();
    assert_eq!(convs.len(), 1);
    let hist = list_channel_conversation_messages(&store, &ch.id, &convs[0].session_id, 20).unwrap();
    assert!(hist
        .iter()
        .any(|m| m.direction == "inbound" && m.attachments.len() == 1 && m.attachments[0].mime_type == "image/png"));
    assert!(hist
        .iter()
        .any(|m| m.direction == "outbound" && m.attachments.len() == 1 && m.attachments[0].filename == "wx_out.png"));

    stop.store(true, Ordering::Relaxed);
}

#[test]
fn im_model_override_cross_provider_isolation_and_weixin_qr_ssrf_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("im-sec.db")).unwrap();
    let vault = Vault::open(tmp.path().join("vault.json")).unwrap();
    vault.set_secret("cred_anthropic_prod", "sk-ant-from-cred-ref").unwrap();

    // Configure applied_config with two connections + a disabled one + an empty-endpoint one
    store
        .set_kv(
            nola_modules::tool_policy::KV_APPLIED_CONFIG,
            &json!({
                "llm": {
                    "connections": [
                        {
                            "id": "conn_openai",
                            "provider": "openai",
                            "protocol": "chat_completions",
                            "endpoint": "https://api.openai.com/v1",
                            "headers": { "X-OpenAI-Org": "org-secret-123" },
                            "models": [{ "id": "gpt-4o" }]
                        },
                        {
                            "id": "conn_anthropic",
                            "provider": "anthropic",
                            "protocol": "anthropic_messages",
                            "endpoint": "https://api.anthropic.com/v1",
                            "credential_ref": "cred_anthropic_prod",
                            "models": [{ "id": "claude-sonnet-4" }]
                        },
                        {
                            "id": "conn_disabled",
                            "provider": "disabled",
                            "protocol": "chat_completions",
                            "endpoint": "https://disabled.example.com/v1",
                            "models": [{ "id": "disabled-m" }]
                        },
                        {
                            "id": "conn_empty_url",
                            "provider": "broken",
                            "protocol": "chat_completions",
                            "endpoint": "",
                            "models": [{ "id": "broken-m" }]
                        }
                    ]
                }
            }),
        )
        .unwrap();
    store
        .set_kv("model_disabled_connections", &json!(["conn_disabled"]))
        .unwrap();

    let mut default_route = test_route();
    default_route.connection_id = "conn_openai".into();
    default_route.model = "gpt-4o".into();
    default_route.endpoint = "https://api.openai.com/v1".into();
    default_route.api_key = "sk-openai-default".into();
    default_route.temperature = Some(0.9);
    default_route.top_p = Some(0.8);
    default_route.top_k = Some(40);
    default_route.max_output_tokens = Some(4096);
    default_route.compact_threshold_tokens = Some(12000);
    default_route.reasoning_effort = Some("high".into());
    default_route
        .headers
        .insert("X-OpenAI-Org".into(), "org-secret-123".into());

    // Disabled connection and empty-endpoint cross-connection must be filtered out
    let available = list_im_available_models(&store, &default_route);
    assert!(!available.iter().any(|m| m.connection_id == "conn_disabled"));
    assert!(!available.iter().any(|m| m.connection_id == "conn_empty_url"));
    assert!(available.iter().any(|m| m.model_id == "claude-sonnet-4"));

    // Switching across providers must clear old headers, reset parameters, and resolve credential_ref
    let (eff, _, is_override) = resolve_im_effective_model_route(
        &store,
        Some(&vault),
        &default_route,
        Some("claude-sonnet-4"),
    );
    assert!(is_override);
    assert_eq!(eff.connection_id, "conn_anthropic");
    assert_eq!(eff.protocol, ModelProtocol::AnthropicMessages);
    assert_eq!(eff.api_key, "sk-ant-from-cred-ref");
    assert!(
        eff.headers.is_empty(),
        "old provider headers must NEVER leak across connections"
    );
    assert_eq!(eff.temperature, None);
    assert_eq!(eff.top_p, None);
    assert_eq!(eff.top_k, None);
    assert_eq!(eff.max_output_tokens, None);
    assert_eq!(eff.compact_threshold_tokens, None);
    assert_eq!(eff.reasoning_effort, None);

    // WeChat QR SSRF protection: unsaved loopback / private URLs must be rejected
    let qr_err = weixin_ilink_start_qr_login(Some("http://127.0.0.1:9999"), &[])
        .expect_err("loopback base_url must be rejected when not saved");
    assert!(qr_err.contains("invalid weixin base_url"));

    let poll_err = weixin_ilink_poll_qr_status(
        &store,
        Some(&vault),
        "ch_unsaved",
        Some("http://127.0.0.1:9999"),
        "qr123",
    )
    .expect_err("unsaved loopback poll base_url must be rejected");
    assert!(poll_err.contains("invalid weixin base_url"));
}

struct SlowPromptEchoCaller {
    delay: Duration,
    calls: Arc<AtomicUsize>,
}

impl ModelCaller for SlowPromptEchoCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
        let seq = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::sleep(self.delay);
        let last_user = req
            .history
            .iter()
            .rev()
            .find_map(|m| match m {
                nola_types::HistoryMessage::User { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .unwrap_or("");
        let reply = format!("reply#{seq}:{last_user}");
        on_delta(ModelStreamDelta::Text(reply.clone()));
        Ok(NormalizedModelResponse {
            content: reply,
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            response_id: None,
            response_model: None,
            continuation: None,
        })
    }
}

#[test]
fn weixin_concurrent_turns_dedup_and_single_owner_poller_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("wx-concurrency.db");
    let store_a = Store::open(&db_path).unwrap();
    let store_b = Store::open(&db_path).unwrap();

    // Part 1: Two concurrent WeChat polls targeting the exact same session + concurrent compaction
    // must serialize cleanly without ConcurrentSessionConflict, and duplicate message_id must be dropped.
    let poll_seq = Arc::new(AtomicUsize::new(0));
    let poll_seq_c = Arc::clone(&poll_seq);
    let sent_replies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_c = Arc::clone(&sent_replies);

    let (base_url, stop_http) = spawn_http_server(move |_method, url, _headers, body| {
        if url == "/ilink/bot/getupdates" {
            let n = poll_seq_c.fetch_add(1, Ordering::SeqCst);
            let (msg_id, text) = match n {
                0 => (1001i64, "first concurrent wechat msg"),
                1 => (1002i64, "second concurrent wechat msg"),
                _ => (1001i64, "first concurrent wechat msg"), // duplicate redelivery
            };
            let payload = json!({
                "ret": 0,
                "get_updates_buf": format!("buf_{n}"),
                "longpolling_timeout_ms": 5000,
                "msgs": [{
                    "message_id": msg_id,
                    "from_user_id": "o9cq8063_user@im.wechat",
                    "message_type": 1,
                    "context_token": format!("ctx_{n}"),
                    "item_list": [{ "type": 1, "text_item": { "text": text } }]
                }]
            });
            return (200, payload.to_string());
        }
        if url == "/ilink/bot/sendmessage" {
            let v: Value = serde_json::from_str(body).unwrap_or_default();
            if let Some(txt) = v.pointer("/msg/item_list/0/text_item/text").and_then(Value::as_str) {
                sent_c.lock().unwrap().push(txt.to_string());
            }
            return (200, json!({ "ret": 0, "message_id": 9001 }).to_string());
        }
        (404, "{}".into())
    });

    let ch = MessagingChannel {
        id: "ch_weixin_race".into(),
        kind: "weixin".into(),
        name: "WeChat Race".into(),
        endpoint: base_url.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store_a.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store_a,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["o9cq8063_user@im.wechat".into()],
            weixin_base_url: Some(base_url.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let llm_calls = Arc::new(AtomicUsize::new(0));
    let caller: Arc<dyn ModelCaller> = Arc::new(SlowPromptEchoCaller {
        delay: Duration::from_millis(120),
        calls: Arc::clone(&llm_calls),
    });

    let sid = "channel_ch_weixin_race_o9cq8063_user_im_wechat";
    let (s1, c1, ch1, ws1) = (store_a.clone(), Arc::clone(&caller), ch.clone(), tmp.path().to_path_buf());
    let (s2, c2, ch2, ws2) = (store_b.clone(), Arc::clone(&caller), ch.clone(), tmp.path().to_path_buf());
    let s3 = store_b.clone();

    let t1 = std::thread::spawn(move || {
        poll_weixin_ilink_once(&s1, c1, test_route(), &ws1, &ch1, "tok_race", 5_000).unwrap()
    });
    let t2 = std::thread::spawn(move || {
        poll_weixin_ilink_once(&s2, c2, test_route(), &ws2, &ch2, "tok_race", 5_000).unwrap()
    });
    let t3 = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        nola_engine::compact_session_now(&s3, None, None, sid).unwrap()
    });

    let (p1, _) = t1.join().unwrap();
    let (p2, _) = t2.join().unwrap();
    let _compact = t3.join().unwrap();
    assert_eq!(p1, 1);
    assert_eq!(p2, 1);
    assert_eq!(llm_calls.load(Ordering::SeqCst), 2);

    let replies = sent_replies.lock().unwrap().clone();
    assert_eq!(replies.len(), 2, "both concurrent turns must reply cleanly: {replies:?}");
    assert!(
        replies.iter().all(|r| !r.contains("Error:") && !r.contains("conflict") && !r.contains("revision")),
        "must never emit ConcurrentSessionConflict to WeChat: {replies:?}"
    );
    assert!(replies.iter().any(|r| r.contains("first concurrent wechat msg")));
    assert!(replies.iter().any(|r| r.contains("second concurrent wechat msg")));

    // Persisted session_state must contain both user prompts in clean sequential history.
    let persisted = store_a.get_kv(&format!("session_state:{sid}")).unwrap().unwrap();
    let history = persisted["history"].as_array().unwrap();
    let user_texts: Vec<&str> = history
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert_eq!(user_texts.len(), 2, "both turns must persist in session_state: {user_texts:?}");
    assert!(persisted["revision"].as_u64().unwrap_or(0) >= 2);

    // Duplicate message_id=1001 redelivery must be skipped cleanly without calling LLM again.
    let (dup_processed, _) =
        poll_weixin_ilink_once(&store_a, Arc::clone(&caller), test_route(), tmp.path(), &ch, "tok_race", 5_000)
            .unwrap();
    assert_eq!(dup_processed, 0, "duplicate WeChat message_id must be deduplicated");
    assert_eq!(llm_calls.load(Ordering::SeqCst), 2);
    stop_http.store(true, Ordering::Relaxed);

    // Part 2: Two ImGatewaySupervisor instances + rapid disable/re-enable must enforce single-owner poller lease.
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let total_polls = Arc::new(AtomicUsize::new(0));
    let (if_c, max_c, tot_c) = (Arc::clone(&in_flight), Arc::clone(&max_in_flight), Arc::clone(&total_polls));

    let slow_server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let slow_base_url = format!("http://{}", slow_server.server_addr().to_ip().unwrap());
    let stop_slow_http = Arc::new(AtomicBool::new(false));
    {
        let srv = Arc::clone(&slow_server);
        let stop_c = Arc::clone(&stop_slow_http);
        std::thread::spawn(move || {
            while !stop_c.load(Ordering::Relaxed) {
                let Ok(Some(req)) = srv.recv_timeout(Duration::from_millis(50)) else {
                    continue;
                };
                let (if_t, max_t, tot_t) = (Arc::clone(&if_c), Arc::clone(&max_c), Arc::clone(&tot_c));
                std::thread::spawn(move || {
                    if req.url() == "/ilink/bot/getupdates" {
                        let cur = if_t.fetch_add(1, Ordering::SeqCst) + 1;
                        max_t.fetch_max(cur, Ordering::SeqCst);
                        tot_t.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(250));
                        if_t.fetch_sub(1, Ordering::SeqCst);
                        let body = json!({ "ret": 0, "get_updates_buf": "slow_buf", "longpolling_timeout_ms": 5000, "msgs": [] }).to_string();
                        let _ = req.respond(tiny_http::Response::from_string(body));
                    } else {
                        let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
                    }
                });
            }
        });
    }

    let ch_lease = MessagingChannel {
        id: "ch_weixin_lease".into(),
        kind: "weixin".into(),
        name: "WeChat Lease".into(),
        endpoint: slow_base_url.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store_a.insert_module_record(KIND_MESSAGING, &ch_lease.id, &ch_lease).unwrap();
    store_a.set_kv(&format!("messaging_secret:{}", ch_lease.id), &json!("tok_lease")).unwrap();
    save_im_channel_config(
        &store_a,
        &ch_lease.id,
        &ImChannelConfig {
            weixin_base_url: Some(slow_base_url),
            ..Default::default()
        },
    )
    .unwrap();
    // Disable first test channel so supervisors only manage ch_weixin_lease.
    let mut ch_disabled = ch.clone();
    ch_disabled.enabled = false;
    store_a.insert_module_record(KIND_MESSAGING, &ch_disabled.id, &ch_disabled).unwrap();

    let sup1 = ImGatewaySupervisor::new();
    let sup2 = ImGatewaySupervisor::new();
    let shut1 = Arc::new(AtomicBool::new(false));
    let shut2 = Arc::new(AtomicBool::new(false));
    let route_provider = Arc::new(|| Some(test_route()));
    let caller_provider: Arc<dyn Fn() -> Arc<dyn ModelCaller> + Send + Sync> =
        Arc::new(|| Arc::new(StreamingEchoCaller { reply: "ok".into() }));

    sup1.reconcile(&store_a, None, tmp.path(), Arc::clone(&route_provider), Arc::clone(&caller_provider), &shut1);
    std::thread::sleep(Duration::from_millis(60));
    // Competing supervisor on a separate Store handle must NOT spawn a second poller.
    sup2.reconcile(&store_b, None, tmp.path(), Arc::clone(&route_provider), Arc::clone(&caller_provider), &shut2);

    // Rapid disable -> reconcile -> re-enable -> reconcile while slow poll is still in flight
    // must NOT spawn a competing second poller either.
    let mut ch_off = ch_lease.clone();
    ch_off.enabled = false;
    store_a.insert_module_record(KIND_MESSAGING, &ch_off.id, &ch_off).unwrap();
    sup1.reconcile(&store_a, None, tmp.path(), Arc::clone(&route_provider), Arc::clone(&caller_provider), &shut1);
    store_a.insert_module_record(KIND_MESSAGING, &ch_lease.id, &ch_lease).unwrap();
    sup1.reconcile(&store_a, None, tmp.path(), Arc::clone(&route_provider), Arc::clone(&caller_provider), &shut1);

    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(
        max_in_flight.load(Ordering::SeqCst),
        1,
        "at most ONE poller may ever run concurrently for a WeChat channel"
    );
    assert!(total_polls.load(Ordering::SeqCst) >= 1);

    // Stopping sup1 releases the lease so sup2 can seamlessly take over.
    shut1.store(true, Ordering::Relaxed);
    sup1.stop_all();
    std::thread::sleep(Duration::from_millis(350));
    let polls_before_takeover = total_polls.load(Ordering::SeqCst);
    sup2.reconcile(&store_b, None, tmp.path(), Arc::clone(&route_provider), Arc::clone(&caller_provider), &shut2);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline && total_polls.load(Ordering::SeqCst) <= polls_before_takeover {
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        total_polls.load(Ordering::SeqCst) > polls_before_takeover,
        "sup2 must acquire channel lease once sup1 releases it"
    );
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);

    shut2.store(true, Ordering::Relaxed);
    sup2.stop_all();
    stop_slow_http.store(true, Ordering::Relaxed);
}

#[test]
fn feishu_rapid_same_chat_messages_serialize_and_dedup_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("feishu-rapid.db")).unwrap();

    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();

    std::thread::spawn(move || {
        let Ok((mut stream, _)) = ws_listener.accept() else { return };
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() { return; }
            req_buf.push(byte[0]);
        }
        let req_str = String::from_utf8_lossy(&req_buf);
        let ws_key = req_str
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim().to_string()))
            .unwrap();
        let accept = BASE64.encode(
            ring::digest::digest(
                &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
                format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .as_ref(),
        );
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();

        let ping_raw = ws_server_read_client_binary(&mut stream).unwrap();
        let ping_frame = FeishuPbFrame::decode(&ping_raw).unwrap();
        let pong = FeishuPbFrame {
            seq_id: ping_frame.seq_id,
            service: 77,
            method: 0,
            headers: vec![("type".into(), "pong".into())],
            payload: Some(br#"{"PingInterval":60}"#.to_vec()),
            ..Default::default()
        };
        ws_server_send_binary(&mut stream, &pong.encode());

        // Push 2 distinct messages + 1 duplicate redelivery back-to-back into the exact same chat.
        for (seq, mid, text) in [
            (301u64, "om_rapid_1", "rapid feishu one"),
            (302u64, "om_rapid_2", "rapid feishu two"),
            (303u64, "om_rapid_1", "rapid feishu one"),
        ] {
            let event_payload = json!({
                "header": { "event_type": "im.message.receive_v1" },
                "event": {
                    "sender": { "sender_id": { "open_id": "ou_rapid_user" } },
                    "message": {
                        "message_id": mid,
                        "message_type": "text",
                        "chat_id": "oc_rapid_chat",
                        "content": json!({ "text": text }).to_string()
                    }
                }
            });
            let data_frame = FeishuPbFrame {
                seq_id: seq,
                log_id: 77000 + seq,
                service: 77,
                method: 1,
                headers: vec![("type".into(), "event".into())],
                payload: Some(event_payload.to_string().into_bytes()),
                ..Default::default()
            };
            ws_server_send_binary(&mut stream, &data_frame.encode());
            let _ = ws_server_read_client_binary(&mut stream);
        }
        std::thread::sleep(Duration::from_millis(1200));
    });

    let finished_cards: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let finished_c = Arc::clone(&finished_cards);
    let card_counter = Arc::new(AtomicUsize::new(0));
    let card_counter_c = Arc::clone(&card_counter);

    let (domain, stop_http) = spawn_http_server(move |_method, url, _headers, body| {
        if url == "/callback/ws/endpoint" {
            return (
                200,
                json!({
                    "code": 0,
                    "data": {
                        "URL": format!("ws://127.0.0.1:{ws_port}/ws?service_id=77"),
                        "ClientConfig": { "PingInterval": 60 }
                    }
                })
                .to_string(),
            );
        }
        if url == "/open-apis/auth/v3/tenant_access_token/internal" {
            return (200, json!({ "code": 0, "tenant_access_token": "t-feishu-rapid" }).to_string());
        }
        if url == "/open-apis/cardkit/v1/cards" {
            let id = card_counter_c.fetch_add(1, Ordering::SeqCst) + 1;
            return (200, json!({ "code": 0, "data": { "card_id": format!("card_rapid_{id}") } }).to_string());
        }
        if url.contains("/cardkit/v1/cards/") && url.contains("/elements/") && url.ends_with("/content") {
            let v: Value = serde_json::from_str(body).unwrap_or_default();
            if let Some(c) = v["content"].as_str() {
                finished_c.lock().unwrap().push(c.to_string());
            }
            return (200, json!({ "code": 0 }).to_string());
        }
        if url.contains("/cardkit/v1/cards/") || url.starts_with("/open-apis/im/v1/messages") {
            return (200, json!({ "code": 0 }).to_string());
        }
        (404, "{}".into())
    });

    let ch = MessagingChannel {
        id: "ch_feishu_rapid".into(),
        kind: "feishu".into(),
        name: "Feishu Rapid".into(),
        endpoint: domain.clone(),
        enabled: true,
        updated_at_ms: now_ms(),
    };
    store.insert_module_record(KIND_MESSAGING, &ch.id, &ch).unwrap();
    save_im_channel_config(
        &store,
        &ch.id,
        &ImChannelConfig {
            allowed_users: vec!["ou_rapid_user".into()],
            feishu_app_id: Some("cli_rapid".into()),
            feishu_domain: Some(domain.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let llm_calls = Arc::new(AtomicUsize::new(0));
    let caller: Arc<dyn ModelCaller> = Arc::new(SlowPromptEchoCaller {
        delay: Duration::from_millis(120),
        calls: Arc::clone(&llm_calls),
    });

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_c = Arc::clone(&shutdown);
    let finished_wait = Arc::clone(&finished_cards);
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && finished_wait.lock().unwrap().len() < 2 {
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(150));
        shutdown_c.store(true, Ordering::Relaxed);
    });

    let _ = run_feishu_ws_session(
        &store,
        caller,
        test_route(),
        tmp.path(),
        &ch,
        "cli_rapid",
        "sec_rapid",
        &domain,
        &shutdown,
    );

    // Wait briefly for the serialized turn threads to finish writing session_state.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline && finished_cards.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(30));
    }

    assert_eq!(llm_calls.load(Ordering::SeqCst), 2, "duplicate Feishu message_id must be skipped");
    let cards = finished_cards.lock().unwrap().clone();
    assert_eq!(cards.len(), 2, "both rapid Feishu messages must finish cleanly: {cards:?}");
    assert!(
        cards.iter().all(|c| !c.contains("Error:") && !c.contains("conflict") && !c.contains("revision")),
        "must never emit ConcurrentSessionConflict to Feishu: {cards:?}"
    );
    assert!(cards.iter().any(|c| c.contains("rapid feishu one")));
    assert!(cards.iter().any(|c| c.contains("rapid feishu two")));

    let sid = "channel_ch_feishu_rapid_oc_rapid_chat";
    let persisted = store.get_kv(&format!("session_state:{sid}")).unwrap().unwrap();
    let user_count = persisted["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .count();
    assert_eq!(user_count, 2, "both Feishu turns must be persisted in session_state");

    stop_http.store(true, Ordering::Relaxed);
}
