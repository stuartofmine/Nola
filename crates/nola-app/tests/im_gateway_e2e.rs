// SPDX-License-Identifier: Apache-2.0
//! Real-protocol end-to-end tests for Nola's native IM Gateway:
//! 1. Telegram long-polling + deny-by-default pairing code gate + streaming editMessageText
//! 2. Feishu official WebSocket (`pbbp2.Frame` over RFC 6455 WS) + instant ACK + CardKit v1 streaming
//! 3. Personal WeChat official Tencent iLink Bot API (QR login -> Vault -> getupdates -> sendmessage with context_token)
//! 4. Real `nola channel` CLI subcommands (`add`, `list`, `approve`, `remove`)

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use nola_engine::ModelCaller;
use nola_modules::automations_messaging::{resolve_channel_secret, KIND_MESSAGING};
use nola_modules::im_gateway::{
    approve_pairing_or_sender, list_pending_pairings, load_im_channel_config,
    poll_telegram_long_once, poll_weixin_ilink_once, run_feishu_ws_session, save_im_channel_config,
    weixin_ilink_poll_qr_status, weixin_ilink_start_qr_login, FeishuPbFrame, ImChannelConfig,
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

    // 1. Start QR login and poll until confirmed.
    let qr = weixin_ilink_start_qr_login(Some(&base_url), &[]).unwrap();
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

    // 1. /help & /status
    let help = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/help", |_| {}).unwrap();
    assert!(help.contains("/new") && help.contains("/sessions") && help.contains("/use") && help.contains("/workspace"));

    // 2. /sessions lists the desktop session
    let list = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/sessions", |_| {}).unwrap();
    assert!(list.contains("sess_desktop") && list.contains("重构渲染引擎"));

    // 3. /use with prefix switches both session and workspace
    let used = run_im_agent_turn(&store, Arc::clone(&caller), test_route(), tmp.path(), &ch, "chat1", "u1", "/use sess_desktop", |_| {}).unwrap();
    assert!(used.contains("sess_desktop_998877"));
    let (sid, ws) = resolve_im_thread_binding(&store, &ch.id, "chat1", tmp.path());
    assert_eq!(sid, "sess_desktop_998877");
    assert_eq!(ws, alt_ws);

    // 4. /new starts a fresh session while keeping the switched workspace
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
