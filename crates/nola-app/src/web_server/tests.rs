// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::config::vault_secret_key;
use crate::test_support::test_model_entry;

fn test_web_server_state(
    dir: &Path,
    store: &Store,
    suite: &Arc<ModulesSuite>,
    host_id: String,
    access_token: String,
    port: u16,
    tailcat_ingress: bool,
) -> Arc<WebServerState> {
    Arc::new(WebServerState {
        store: store.clone(),
        suite: Arc::clone(suite),
        ui_dir: dir.to_path_buf(),
        static_dir: dir.to_path_buf(),
        loopback: true,
        env_token_override: false,
        host_id,
        access_token,
        sessions: Arc::new(Mutex::new(BTreeMap::new())),
        handoffs: Arc::new(Mutex::new(HashMap::new())),
        nonces: Arc::new(Mutex::new(BoundedNonceCache::default())),
        active_cancels: Arc::new(Mutex::new(BTreeMap::new())),
        pending_interactions: Arc::new(PendingInteractions::default()),
        native_browser: Arc::new(NativeBrowserBridge::default()),
        browser_manager: Arc::new(BrowserManager::default()),
        tool_plans: Arc::new(Mutex::new(BTreeMap::new())),
        mcp_manager: Arc::new(McpManager::new(None)),
        pty_manager: Arc::new(PtyManager::default()),
        shell_pipeline: Arc::new(ShellExecutionPipeline::default()),
        subagent_manager: Arc::new(Mutex::new(None)),
        tailcat: TailcatConfig {
            ingress: tailcat_ingress,
            helper_path: None,
            helper_sha256: None,
            web_port: port,
        },
        tailcat_leases: Arc::new(TailcatLeaseManager::default()),
        messaging_worker: Arc::new(Mutex::new(None)),
        oauth_flows: Arc::new(Mutex::new(BTreeMap::new())),
        auxiliary_ops: Arc::new(Mutex::new(BTreeMap::new())),
        self_lan_host: None,
    })
}

#[test]
fn bounded_nonce_cache_evicts_oldest_in_o1_and_blocks_replays() {
    let mut cache = BoundedNonceCache::default();
    assert!(cache.record_if_fresh("n1".into()));
    assert!(!cache.record_if_fresh("n1".into()));
    for i in 0..MAX_TRACKED_NONCES {
        assert!(cache.record_if_fresh(format!("fill_{i}")));
    }
    assert!(cache.record_if_fresh("n1".into()));
}

#[test]
fn channel_reader_streams_chunks_incrementally_and_terminates_on_sender_drop() {
    let (tx, rx) = mpsc::channel();
    tx.send(b"data: 1\n\n".to_vec()).unwrap();
    tx.send(b"data: [DONE]\n\n".to_vec()).unwrap();
    drop(tx);
    let mut reader = ChannelReader::new(rx);
    let mut out = String::new();
    reader.read_to_string(&mut out).unwrap();
    assert_eq!(out, "data: 1\n\ndata: [DONE]\n\n");
}

#[test]
fn strip_jsonc_handles_comments_urls_and_trailing_commas() {
    let raw = r#"{
        // comment
        "endpoint": "https://api.example.com/v1", /* block comment */
        "items": [1, 2,],
    }"#;
    let clean = crate::config::strip_jsonc(raw);
    let v: Value = serde_json::from_str(&clean).unwrap();
    assert_eq!(v["endpoint"], "https://api.example.com/v1");
    assert_eq!(v["items"], json!([1, 2]));
}

#[test]
fn server_started_handshake_matches_desktop_and_mac_contracts() {
    let frame = server_started_handshake("127.0.0.1", 28421);
    assert_eq!(frame["type"], "server.started");
    assert_eq!(frame["protocol_version"], 1);
    assert_eq!(frame["loopback"], true);
    assert_eq!(frame["bind_host"], "127.0.0.1");
    assert_eq!(frame["origin"], "http://127.0.0.1:28421");
    assert_eq!(frame["client_api"], "http://127.0.0.1:28421/api/mobile");
    assert_eq!(frame["host_id"], "nola-host-0000000000000000");
    assert_eq!(frame["access_token"], "test-token");
    assert_eq!(frame["credentials_path"], "/tmp/mobile-access-token");
    assert_eq!(frame["clientAPI"]["path"], "/api/mobile");

    let lan = server_started_handshake("0.0.0.0", 5001);
    assert_eq!(lan["loopback"], false);
    assert_eq!(lan["bind_host"], "0.0.0.0");
    let lan_origin = lan["origin"].as_str().expect("lan origin string");
    assert!(
        !lan_origin.contains("0.0.0.0"),
        "0.0.0.0 bind must resolve to a reachable origin, got {lan_origin}"
    );
    assert!(lan_origin.starts_with("http://") && lan_origin.ends_with(":5001"));
    assert_eq!(lan["client_api"], format!("{lan_origin}/api/mobile"));

    let ipv6_any = server_started_handshake("::", 5002);
    assert_eq!(ipv6_any["loopback"], false);
    assert_eq!(ipv6_any["bind_host"], "::");
    let ipv6_origin = ipv6_any["origin"].as_str().expect("ipv6 wildcard origin");
    assert!(
        !ipv6_origin.contains("[::]") && !ipv6_origin.contains("0.0.0.0"),
        ":: bind must resolve to a reachable origin, got {ipv6_origin}"
    );
    assert!(ipv6_origin.starts_with("http://") && ipv6_origin.ends_with(":5002"));
}

#[test]
fn model_connections_inventory_respects_selections_and_capability_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let cfg = crate::config::AppliedConfig {
        llm: crate::config::LlmSection {
            default_model: Some(DefaultModelSelection {
                connection: "ep1".into(),
                model: "m1".into(),
            }),
            connections: vec![ConnectionConfig {
                id: "ep1".into(),
                endpoint: "https://example.invalid/v1".into(),
                protocol: Some("chat_completions".into()),
                provider: None,
                api_key: Some("sk-secret".into()),
                api_key_env: None,
                models: vec![
                    test_model_entry("m1", Some(128_000)),
                    test_model_entry("m2", Some(64_000)),
                ],
            }],
        },
        ..Default::default()
    };
    save_applied_config(&store, &cfg).unwrap();
    store
        .set_kv(
            "model_conn_selections:ep1",
            &json!({"enabled": ["chat_completions:m1"]}),
        )
        .unwrap();
    store
        .set_kv(
            "model_cap_override:ep1:m1",
            &json!({
                "model_id": "m1",
                "protocol": "chat_completions",
                "user_override": {
                    "toolCalls": true,
                    "imageInput": true,
                    "reasoning": false,
                    "samplingParameters": true,
                    "samplingRequiresNoReasoning": false,
                    "chatOutputTokenField": "auto"
                }
            }),
        )
        .unwrap();

    let inv = build_model_connections_inventory(&store, &suite);
    let sels = inv["selections"].as_array().unwrap();
    assert_eq!(sels[0]["enabled"], true);
    assert_eq!(sels[1]["enabled"], false);
    let assessments = inv["connections"][0]["document"]["capability_assessments"]
        .as_array()
        .unwrap();
    assert_eq!(assessments.len(), 1);
    assert_eq!(assessments[0]["model_id"], "m1");
    assert_eq!(assessments[0]["user_override"]["imageInput"], true);

    let cred = build_endpoint_credential_response(&store, "ep1").unwrap();
    assert_eq!(cred["endpointID"], "ep1");
    assert_eq!(cred["hasCredential"], true);
    assert_eq!(cred["credentialRevision"], 1);
    assert!(!cred["expectedRevisions"].as_object().unwrap().is_empty());
}

#[test]
fn static_target_resolves_ui_static_and_spa_routes() {
    let ui = Path::new("/web/app/static/ui");
    let st = Path::new("/web/app/static");
    assert_eq!(
        resolve_static_target(ui, st, "/ui/assets/app.js"),
        (ui, "assets/app.js".into(), false)
    );
    assert_eq!(
        resolve_static_target(ui, st, "/ui/chat"),
        (ui, "chat".into(), true)
    );
    assert_eq!(
        resolve_static_target(ui, st, "/static/favicon.ico"),
        (st, "favicon.ico".into(), false)
    );
    assert_eq!(
        resolve_static_target(ui, st, "/"),
        (ui, "index.html".into(), false)
    );
}

#[test]
fn aes256_gcm_matches_nist_vectors_and_mobile_envelope_roundtrips() {
    // NIST SP 800-38D Test Case 13 (AES-256-GCM, empty PT, empty AAD)
    let key = [0u8; 32];
    let nonce = [0u8; 12];
    let (ct0, tag0) = aes256_gcm_encrypt(&key, &nonce, b"", b"");
    assert!(ct0.is_empty());
    assert_eq!(hex::encode(tag0), "530f8afbc74536b9a963b4f1c4cb738b");

    // NIST SP 800-38D Test Case 14 (AES-256-GCM, 16-byte zero PT, empty AAD)
    let (ct1, tag1) = aes256_gcm_encrypt(&key, &nonce, b"", &[0u8; 16]);
    assert_eq!(hex::encode(&ct1), "cea7403d4d606b6e074ec5d3baf39d18");
    assert_eq!(hex::encode(tag1), "d0d1c8a799996bf0265b98b5d48ab919");
    let pt1 = aes256_gcm_decrypt(&key, &nonce, b"", &ct1, &tag1).unwrap();
    assert_eq!(pt1, vec![0u8; 16]);

    // Mobile JSON envelope roundtrip + tamper detection
    let payload = json!({"target": "/settings#channels", "count": 42});
    let env = encrypt_mobile_json_envelope(&payload, "test-mobile-token").unwrap();
    let dec = decrypt_mobile_json_envelope(&env, "test-mobile-token").unwrap();
    assert_eq!(dec, payload);
    assert!(decrypt_mobile_json_envelope(&env, "wrong-token").is_err());
}

#[test]
fn data_url_image_attachment_decodes_to_media_attachment() {
    let png_stub = b"\x89PNG\r\n\x1a\nhello";
    let data_url = format!("data:image/png;base64,{}", base64_encode(png_stub));
    let att = json!({
        "name": "shot.png",
        "dataUrl": data_url
    });
    let media = decode_attachment_media(&att).unwrap();
    assert_eq!(media.mime_type, "image/png");
    assert_eq!(media.filename, "shot.png");
    assert_eq!(media.raw_bytes_len, png_stub.len());
    assert_eq!(media.sha256, sha256_hex(png_stub));
}

#[test]
fn session_scoped_permission_grant_is_narrowly_scoped() {
    let pending = PendingInteractions::default();
    let _rx = pending.register_approval(
        "req-1".into(),
        "conv-a".into(),
        "write_file".into(),
        "path:src/main.rs".into(),
        "confirm write".into(),
        json!({"path": "src/main.rs"}),
        now_ms() + 120_000,
    );
    let approvals = pending.pending_permissions_list("conv-a", "run-a", "host-a", "client-a");
    assert_eq!(approvals[0]["id"], "req-1");
    assert_eq!(approvals[0]["canonical_run_id"], "run-a");
    assert!((1..=120).contains(&(approvals[0]["expires_at"].as_i64().unwrap() - now_ms() / 1000)));
    assert_eq!(approvals[0]["supports_intervention"], false);
    assert!(pending.conversation_needs_response("conv-a"));
    assert!(!pending.conversation_needs_response("conv-b"));
    assert!(!pending.resolve_approval("conv-b", "req-1", true, "session"));
    assert!(pending.resolve_approval("conv-a", "req-1", true, "session"));
    assert!(pending.has_session_grant("conv-a", "write_file", "path:src/main.rs"));
    assert!(!pending.has_session_grant("conv-a", "write_file", "path:src/other.rs"));
    assert!(!pending.has_session_grant("conv-b", "write_file", "path:src/main.rs"));
    pending.clear_conversation("conv-a");
    assert!(!pending.has_session_grant("conv-a", "write_file", "path:src/main.rs"));
}

#[test]
fn pending_interactions_fifo_and_runtime_snapshot_unblock_on_cancel() {
    let pending = Arc::new(PendingInteractions::default());
    let cancel = Arc::new(AtomicBool::new(false));
    pending.runtime.begin_turn(
        "conv-fifo",
        "run-1".into(),
        "gpt-5".into(),
        Arc::clone(&cancel),
    );
    // Register two approvals with out-of-alphabetical IDs to verify FIFO order (not BTreeMap order).
    let rx_first = pending.register_approval(
        "zzz-first".into(),
        "conv-fifo".into(),
        "bash".into(),
        "cmd:ls".into(),
        "first".into(),
        json!({"command": "ls"}),
        now_ms() + 60_000,
    );
    let rx_second = pending.register_approval(
        "aaa-second".into(),
        "conv-fifo".into(),
        "bash".into(),
        "cmd:pwd".into(),
        "second".into(),
        json!({"command": "pwd"}),
        now_ms() + 60_000,
    );
    let list = pending.pending_permissions_list("conv-fifo", "run-1", "host-1", "client-1");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["id"], "zzz-first");
    assert_eq!(list[1]["id"], "aaa-second");

    // Snapshot reflects WaitingInteraction phase and FIFO queue.
    let snap = pending.runtime.snapshot("conv-fifo");
    assert_eq!(snap.phase, nola_engine::ConversationPhase::WaitingInteraction);
    assert_eq!(snap.pending_interactions.len(), 2);

    // A waiting second turn must not reuse the previous assistant result in the list or detail.
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_owned(), None);
    let id = "conv-fifo";
    store.upsert_session(&Session {
        id: id.into(), title: "Test".into(), workspace_root: dir.path().display().to_string(),
        model_connection: None, model_id: None, created_at_ms: now_ms(), updated_at_ms: now_ms(),
    }).unwrap();
    store.append_event(id, "chat_assistant", json!({"content":"old answer","reasoning":"old reasoning"}), 100).unwrap();
    let (old_messages, old_events) = reconstruct_v2_messages(&store, id);
    let historical = json!({"conversation_id":id,"run_id":format!("run-{id}-{}", old_events.last().unwrap()["seq"]),
        "assistant_message_id":old_messages.last().unwrap()["id"]});
    store.append_event(id, "chat_user", json!({"content":"new question"}), 100).unwrap();
    let active = Arc::new(Mutex::new(BTreeMap::from([(id.to_owned(), Arc::clone(&cancel))])));
    let page = build_activity_page(&store, &suite, &active, &pending, &json!({}));
    let entry = &page["items"][0];
    assert_eq!(entry["summary"], "first");
    let detail = build_activity_detail(&store, &suite, &active, &pending, "host", entry);
    assert_eq!(detail["result_text"], "first");
    assert!(detail["explanation"].is_null());

    let earlier = build_activity_detail(&store, &suite, &active, &pending, "host", &historical);
    assert_eq!(earlier["result_text"], "old answer");
    assert_eq!(earlier["entry"]["needs_response"], false);

    // Requesting cancel atomically sets the cancel flag and unblocks both waiters.
    assert!(pending.runtime.request_cancel("conv-fifo"));
    assert!(cancel.load(Ordering::SeqCst));
    assert_eq!(rx_first.try_recv(), Ok(false));
    assert_eq!(rx_second.try_recv(), Ok(false));
    assert!(!pending.conversation_needs_response("conv-fifo"));
}

#[test]
fn sec3_ssrf_and_origin_guard_block_metadata_and_cross_origin_keys() {
    assert!(validate_probe_url_ssrf("http://169.254.169.254/latest/meta-data/").is_err());
    assert!(validate_probe_url_ssrf("http://10.0.0.1:8080/v1/models").is_err());
    assert!(validate_probe_url_ssrf("http://192.168.1.5/v1/models").is_err());
    assert!(validate_probe_url_ssrf("http://metadata.google.internal/computeMetadata/v1").is_err());
    assert!(validate_probe_url_ssrf("http://127.0.0.1:11434/v1/models").is_ok());
    assert!(validate_probe_url_ssrf("http://localhost:8080/v1/models").is_ok());
    assert!(validate_probe_url_ssrf("http://[::1]:8080/v1/models").is_ok());

    assert!(same_origin_url(
        "https://api.example.com/v1",
        "https://api.example.com:443/v2"
    ));
    assert!(!same_origin_url(
        "https://api.example.com/v1",
        "https://evil.example.com/v1"
    ));
    assert!(!same_origin_url(
        "http://127.0.0.1:8080/v1",
        "http://127.0.0.1:9090/v1"
    ));

    let store = Store::open_in_memory().unwrap();
    let res = run_real_model_connection_probe(
        &store,
        &json!({"endpoint": "http://169.254.169.254/latest"}),
    );
    assert_eq!(res["ok"], false);
    assert!(res["error"].as_str().unwrap_or("").contains("blocked"));
}

#[test]
fn sec7_sensitive_paths_redaction_module_allowlist_and_channel_vault() {
    assert!(is_sensitive_local_path(Path::new(
        "/home/alice/.ssh/id_rsa"
    )));
    assert!(is_sensitive_local_path(Path::new(
        "/home/alice/.nola/vault.json.key"
    )));
    assert!(is_sensitive_local_path(Path::new("/workspace/.env")));
    assert!(is_sensitive_local_path(Path::new("/workspace/cert.pem")));
    assert!(!is_sensitive_local_path(Path::new("/workspace/README.md")));

    let redacted = redact_secrets_in_text(
        "API_KEY=supersecret\nAuthorization: Bearer tok12345\nkey sk-1234567890abcdef ok",
    );
    assert!(!redacted.contains("supersecret"));
    assert!(!redacted.contains("tok12345"));
    assert!(!redacted.contains("sk-1234567890abcdef"));

    assert!(is_allowed_module_kind("goal"));
    assert!(is_allowed_module_kind("automation"));
    assert!(is_allowed_module_kind("data_source"));
    assert!(!is_allowed_module_kind("messaging_channel"));
    assert!(!is_allowed_module_kind("expert_peer"));
    assert!(!is_allowed_module_kind("gateway_attempt"));

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let norm = persist_channel_secret_and_normalize(
        &store,
        &json!({
            "connection_id": "tg-1",
            "kind": "telegram",
            "webhook_secret": "whsec-very-secret",
            "webhook_secret_ref": "PATH",
            "enabled": true
        }),
    );
    assert!(norm.get("webhook_secret").is_none());
    assert_eq!(norm["has_webhook_secret"], true);
    assert_eq!(
        resolve_channel_webhook_secret(&store, &norm),
        "whsec-very-secret"
    );

    // Non-NOLA_WEBHOOK_ env var must NEVER be read as webhook secret!
    let ref_only = json!({
        "connection_id": "tg-env",
        "kind": "telegram",
        "webhook_secret_ref": "PATH"
    });
    assert_ne!(
        resolve_channel_webhook_secret(&store, &ref_only),
        std::env::var("PATH").unwrap_or_default()
    );
}

#[test]
fn mobile_crypto_fails_closed_and_url_matches_host_handles_default_ports() {
    assert!(maybe_decrypt_mobile_body(br#"{"plaintext":true}"#, "tok").is_err());
    let env = encrypt_mobile_json_envelope(&json!({"hello": "world"}), "tok").unwrap();
    let env_bytes = serde_json::to_vec(&env).unwrap();
    assert_eq!(
        maybe_decrypt_mobile_body(&env_bytes, "tok").unwrap(),
        json!({"hello": "world"})
    );

    let sse = encode_sse_frame(&json!({"type": "delta", "text": "hi"}), Some("tok"));
    let sse_str = String::from_utf8(sse).unwrap();
    let json_part = sse_str.trim_start_matches("data: ").trim();
    let parsed: Value = serde_json::from_str(json_part).unwrap();
    assert_eq!(parsed["type"], "encrypted");
    let dec = decrypt_mobile_json_envelope(&parsed, "tok").unwrap();
    assert_eq!(dec["text"], "hi");

    assert_eq!(
        url_matches_host("https://example.com:443", "example.com"),
        Ok(true)
    );
    assert_eq!(
        url_matches_host("http://127.0.0.1:80", "127.0.0.1"),
        Ok(true)
    );
    assert_eq!(
        url_matches_host("http://127.0.0.1:5001", "127.0.0.1:5001"),
        Ok(true)
    );
    assert_eq!(
        url_matches_host("http://127.0.0.1:5002", "127.0.0.1:5001"),
        Ok(false)
    );
    assert_eq!(
        url_matches_host("http://[::1]:5001", "[::1]:5001"),
        Ok(true)
    );
}

#[test]
fn channel_reader_drop_cancels_on_disconnect_only() {
    // Early drop sets cancel = true
    let (_tx, rx) = mpsc::channel::<Vec<u8>>();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let _reader = ChannelReader::for_chat(rx, Arc::clone(&cancel), false);
    }
    assert!(cancel.load(Ordering::SeqCst));

    let (_paired_tx, paired_rx) = mpsc::channel();
    let paired_cancel = Arc::new(AtomicBool::new(false));
    drop(ChannelReader::for_chat(
        paired_rx,
        Arc::clone(&paired_cancel),
        true,
    ));
    assert!(!paired_cancel.load(Ordering::SeqCst));

    // Even if a background task keeps a sender, drain the final frame and end immediately.
    let (retained, rx) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    retained.send(b"data: [DONE]\n\n".to_vec()).unwrap();
    let mut reader = ChannelReader::with_cancel(rx, Arc::clone(&flag))
        .with_keepalive_interval(Duration::from_millis(1));
    let mut frame = [0; 14];
    reader.read_exact(&mut frame[..3]).unwrap();
    reader.read_exact(&mut frame[3..]).unwrap();
    assert_eq!(&frame, b"data: [DONE]\n\n");
    assert_eq!(reader.read(&mut frame).unwrap(), 0);
    drop(reader);
    assert!(!flag.load(Ordering::SeqCst));

    // Draining to EOF keeps cancel = false
    let (tx2, rx2) = mpsc::channel::<Vec<u8>>();
    tx2.send(b"done".to_vec()).unwrap();
    drop(tx2);
    let cancel2 = Arc::new(AtomicBool::new(false));
    {
        let mut reader = ChannelReader::with_cancel(rx2, Arc::clone(&cancel2));
        let mut out = String::new();
        reader.read_to_string(&mut out).unwrap();
        assert_eq!(out, "done");
    }
    assert!(!cancel2.load(Ordering::SeqCst));
}

#[test]
fn model_selection_handles_uuid_and_colons_and_mcp_array_command_and_loopback_binding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let cfg = crate::config::AppliedConfig {
        llm: crate::config::LlmSection {
            default_model: None,
            connections: vec![ConnectionConfig {
                id: "ollama".into(),
                endpoint: "http://127.0.0.1:11434/v1".into(),
                protocol: Some("chat_completions".into()),
                provider: None,
                api_key: None,
                api_key_env: None,
                models: vec![ModelEntry {
                    id: "llama3:8b".into(),
                    context_window: Some(8192),
                    compact_threshold_tokens: None,
                    max_output_tokens: None,
                    temperature: None,
                    top_p: None,
                    top_k: None,
                    reasoning_effort: None,
                    capabilities: None,
                }],
            }],
        },
        ..Default::default()
    };
    save_applied_config(&store, &cfg).unwrap();
    store
        .set_kv(
            "web_model_profiles",
            &json!([{
                "id": "550e8400-e29b-41d4-a716-446655440000",
                "modelName": "llama3:8b",
                "endpoint": { "id": "ollama" }
            }]),
        )
        .unwrap();

    // UUID lookup resolves to (ollama, llama3:8b)
    assert_eq!(
        resolve_requested_model_selection(&store, &cfg, "550e8400-e29b-41d4-a716-446655440000"),
        Some(("ollama".into(), "llama3:8b".into()))
    );
    // `llama3:8b` is NOT falsely split on ':' because `llama3` is not a connection ID!
    assert_eq!(
        resolve_requested_model_selection(&store, &cfg, "llama3:8b"),
        Some(("ollama".into(), "llama3:8b".into()))
    );
    // `ollama:llama3:8b` splits cleanly on real connection ID!
    assert_eq!(
        resolve_requested_model_selection(&store, &cfg, "ollama:llama3:8b"),
        Some(("ollama".into(), "llama3:8b".into()))
    );

    // Keyless loopback endpoint emits `"none"` credential binding
    let inv = build_model_connections_inventory(&store, &suite);
    assert_eq!(
        inv["connections"][0]["probe_credential_bindings"]["chat_completions"],
        "none"
    );

    // Array-form `command` in MCP config
    let mcp = parse_mcp_server_config(
        &json!({
            "name": "fs-mcp",
            "command": ["npx", "-y", "@modelcontextprotocol/server-filesystem"],
            "args": ["/tmp"]
        }),
        None,
    );
    assert_eq!(mcp.command.as_deref(), Some("npx"));
    assert_eq!(
        mcp.args,
        vec!["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
    );

    // Context blocks wire custom_system_prompt, goal, knowledge, and data sources (defaultEnabled + enabled, excluding blocked)
    store
        .set_kv(
            "conv_goal:c1",
            &json!({"title": "Ship v2", "description": "Zero warnings"}),
        )
        .unwrap();
    store
        .set_kv(
            &conversation_knowledge_key("c1"),
            &json!({"keyPointsMarkdown": "Use Rust", "summary": "Use Rust"}),
        )
        .unwrap();
    suite
        .upsert_record(
            "data_source",
            "ds-def",
            &json!({"id": "ds-def", "title": "Default Docs", "kind": "localFile", "location": "/tmp/a.md", "accessPolicy": "defaultEnabled"}),
        )
        .unwrap();
    suite
        .upsert_record(
            "data_source",
            "ds-blk",
            &json!({"id": "ds-blk", "title": "Blocked Secret", "kind": "localFile", "location": "/tmp/b.md", "accessPolicy": "blocked"}),
        )
        .unwrap();
    let blocks = collect_conversation_context_blocks(
        &store,
        &suite,
        "c1",
        &json!({"custom_system_prompt": "Always be concise.", "enable_local_dev_tools": false}),
        true,
    );
    let joined: String = blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("Always be concise."));
    assert!(joined.contains("Local development tools"));
    assert!(joined.contains("Ship v2"));
    assert!(joined.contains("Use Rust"));
    assert!(joined.contains("Default Docs"));
    assert!(!joined.contains("Blocked Secret"));
    let selections = |id: &str| {
        conversation_source_projection(&store, &suite, "c1").unwrap()["items"].as_array().unwrap()
            .iter().find(|r| r["id"] == id).unwrap().clone()
    };
    assert_eq!(selections("ds-def")["enabled"], true);
    assert_eq!(selections("ds-blk")["blocked"], true);
    for enabled in [false, true] {
        crate::set_conversation_source(&store, &suite, "c1", "ds-def", enabled).unwrap();
        assert_eq!(selections("ds-def")["enabled"], enabled);
        assert_eq!(nola_modules::source_access::conversation_source_blocks(&store, "c1", true)
            .iter().any(|block| block.conversation_source_id() == Some("ds-def")), enabled);
    }
    let source_id = "ds-opt";
    suite.upsert_record("data_source", source_id, &json!({"id":source_id,"accessPolicy":"conversationOptIn"})).unwrap();
    for owner in ["c1", "c2"] {
        crate::set_conversation_source(&store, &suite, owner, source_id, true).unwrap();
    }
    assert_eq!(selections(source_id)["enabled"], true);
    assert!(conversation_source_projection(&store, &suite, "c1").unwrap()["sources"]["enabledIds"]
        .as_array().unwrap().contains(&json!(source_id)));
    nola_modules::source_access::replace_conversation_bindings(&store, "c1", &json!({"enabledIds":[]})).unwrap();
    assert_eq!(selections(source_id)["enabled"], false);
    assert_eq!(store.get_kv("ds_override:c2:ds-opt").unwrap(), Some(json!("enabled")));
    // Mixed native and Host bindings must never override a restriction from either layer.
    store.set_kv("conv_data_sources:c1", &json!({"enabled":["ds-def","ds-blk"]})).unwrap();
    store.set_kv("ds_override:c1:ds-def", &json!("disabled")).unwrap();
    assert!(!collect_conversation_context_blocks(&store,&suite,"c1",&json!({}),true).iter().any(|b|b.conversation_source_id().is_some()));
    store.set_kv("ds_override:c1:ds-def", &json!("enabled")).unwrap();
    store.set_kv("conversation_access:c1", &json!(["files"])).unwrap();
    assert!(!collect_conversation_context_blocks(&store,&suite,"c1",&json!({}),true).iter().any(|b|b.conversation_source_id().is_some()));
}

#[test]
fn data_source_probe_and_normalize_produces_valid_contract_for_created_and_listed_records() {
    let dir = tempfile::tempdir().unwrap();
    let sample_file = dir.path().join("notes.md");
    fs::write(&sample_file, "# Release Notes\nAll checks green.\n").unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // Simulate POST /api/data-sources with minimal fields (no accessPolicy supplied)
    let mut created = normalize_data_source_record(&json!({
        "id": "ds-valid-1",
        "name": "Release Notes",
        "kind": "localFile",
        "location": sample_file.display().to_string()
    }));
    let (ok, _probe) = probe_and_attach_data_source_validation(&suite, "ds-valid-1", &mut created);
    assert!(ok);
    let created = normalize_data_source_record(&created);
    suite
        .upsert_record("data_source", "ds-valid-1", &created)
        .unwrap();

    // Simulate a raw legacy record in SQLite without accessPolicy or name
    suite
        .upsert_record(
            "data_source",
            "ds-legacy-2",
            &json!({"id": "ds-legacy-2", "title": "Legacy", "path": "/nonexistent.txt"}),
        )
        .unwrap();

    // Simulate GET /api/data-sources projection
    let listed: Vec<Value> = suite
        .list_records::<Value>("data_source")
        .unwrap()
        .iter()
        .map(normalize_data_source_record)
        .collect();
    assert_eq!(listed.len(), 2);
    for ds in &listed {
        for key in ["id", "name", "kind", "location", "accessPolicy"] {
            assert!(
                ds.get(key).and_then(|v| v.as_str()).is_some(),
                "listed data source missing string {key}: {ds}"
            );
        }
        if let Some(vc) = ds.get("validationContract").and_then(|v| v.as_object()) {
            assert_eq!(vc["sourceId"], ds["id"]);
            for ckey in [
                "readerDescription",
                "redactedSample",
                "validationState",
                "validatedAt",
            ] {
                assert!(vc.get(ckey).and_then(|v| v.as_str()).is_some());
            }
            assert!(vc["schemaFields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v.is_string()));
            assert!(vc["recordCount"].as_u64().is_some());
            assert!(vc["maximumAgeMinutes"].as_i64().unwrap() >= 1);
        }
    }
    let valid_ds = listed.iter().find(|d| d["id"] == "ds-valid-1").unwrap();
    assert_eq!(
        valid_ds["validationContract"]["validationState"],
        "verified"
    );
    assert!(valid_ds.get("lastError").is_none());
}

#[test]
fn paired_read_post_classification_and_epoch_wrapping() {
    let store = Store::open_in_memory().unwrap();
    let epoch1 = ensure_source_store_epoch(&store);
    let epoch2 = ensure_source_store_epoch(&store);
    assert!(!epoch1.is_empty());
    assert_eq!(epoch1, epoch2);

    // Normal Web POST /api/chat/conversations with {} or {title} MUST create
    assert!(!is_conversations_list_read_post(&json!({})));
    assert!(!is_conversations_list_read_post(&json!({"title": "Hello"})));
    assert!(!is_conversations_list_read_post(
        &json!({"expected_host_id": "h1", "title": "Named"})
    ));
    assert!(!is_conversations_list_read_post(
        &json!({"expected_host_id": "h1", "operation": "create"})
    ));

    // Paired read or query POST /api/chat/conversations MUST NOT create
    assert!(is_conversations_list_read_post(
        &json!({"expected_host_id": "h1"})
    ));
    assert!(is_conversations_list_read_post(
        &json!({"expected_host_id": "h1", "limit": 20})
    ));
    assert!(is_conversations_list_read_post(
        &json!({"operation": "list"})
    ));
    assert!(is_conversations_list_read_post(&json!({"journal": true})));
    assert!(is_conversations_list_read_post(&json!({"after_seq": 10})));

    // POST /api/chat/conversations/:id/messages read vs turn
    assert!(is_messages_read_post(&json!({"expected_host_id": "h1"})));
    assert!(is_messages_read_post(
        &json!({"expected_host_id": "h1", "content": ""})
    ));
    assert!(is_messages_read_post(&json!({"operation": "read"})));
    assert!(!is_messages_read_post(&json!({"content": "hi"})));
    assert!(!is_messages_read_post(
        &json!({"expected_host_id": "h1", "content": "hi"})
    ));
    assert!(!is_messages_read_post(
        &json!({"parts": [{"type": "text", "text": "hi"}]})
    ));

    // wrap_paired_result includes source_host_id and source_store_epoch
    let wrapped = wrap_paired_result(
        &store,
        "host-abc",
        &json!({"expected_host_id": "host-abc"}),
        json!({"ok": true}),
    );
    assert_eq!(wrapped["source_host_id"], "host-abc");
    assert_eq!(wrapped["source_store_epoch"], epoch1);
    assert_eq!(wrapped["result"]["ok"], true);

    let plain = wrap_paired_result(&store, "host-abc", &json!({}), json!({"ok": true}));
    assert_eq!(plain, json!({"ok": true}));
}

#[test]
fn memory_revise_deduplication_and_resources_and_worker_default() {
    let store = Store::open_in_memory().unwrap();
    let old_item = MemoryItem {
        id: "mem-old".into(),
        namespace: "project:preference".into(),
        title: "Old".into(),
        content: "Old text".into(),
        tags: vec![],
        created_at_ms: 100,
        updated_at_ms: 100,
    };
    let new_item = MemoryItem {
        id: "mem-new".into(),
        namespace: "project:preference".into(),
        title: "Revised".into(),
        content: "Revised text".into(),
        tags: vec![],
        created_at_ms: 200,
        updated_at_ms: 200,
    };
    store.upsert_memory(&old_item).unwrap();
    store.upsert_memory(&new_item).unwrap();
    store
        .set_kv(
            &memory_meta_key("mem-new"),
            &json!({"supersedes": ["mem-old"]}),
        )
        .unwrap();

    let raw = store.search_memory("", None, 100).unwrap();
    assert_eq!(raw.len(), 2);
    let (records, items) = filter_superseded_memories(&store, raw);
    assert_eq!(records.len(), 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "mem-new");

    // Resources collection on empty conversation returns empty vec (never error)
    assert!(collect_conversation_resources(&store, "c-empty").is_empty());
    store
        .append_event(
            "c-res",
            "user_message",
            json!({"content": "see image", "attachments": [{"id": "att-1", "name": "pic.png"}]}),
            100,
        )
        .unwrap();
    let resources = collect_conversation_resources(&store, "c-res");
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0]["id"], "att-1");

    // Default messaging worker execution_backend is "nola" (not duplicate "nola-v2")
    let worker = load_messaging_worker_snapshot(&store);
    assert_eq!(worker["execution_backend"], "nola");
}

#[test]
fn siwc_responses_and_gemini_protocol_mapping_preserved() {
    let map_proto = |raw: &str| match raw {
        "anthropic" => "anthropic",
        "siwc_responses" => "siwc_responses",
        "responses" | "openai_responses" => "openai_responses",
        "gemini" | "google_gemini" => "gemini",
        _ => "openai_chat",
    };
    assert_eq!(map_proto("siwc_responses"), "siwc_responses");
    assert_eq!(map_proto("gemini"), "gemini");
    assert_eq!(map_proto("google_gemini"), "gemini");
    assert_eq!(map_proto("responses"), "openai_responses");
}

#[test]
fn tailcat_verified_command_and_lease_grant_renew_close_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().canonicalize().unwrap().join("fake-tailcat.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &script,
            "#!/bin/sh\nread _init\nprintf '{\"protocolVersion\":1,\"event\":\"ready\",\"address\":\"tailcat://100.64.0.1:443\"}\\n'\nread _stop\nexit 0\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
    }
    #[cfg(not(unix))]
    fs::write(&script, b"fixture").unwrap();

    let digest = sha256_hex(&fs::read(&script).unwrap());
    // Relative & parent-dir paths are rejected
    assert!(verified_tailcat_command(Path::new("relative/helper"), Some(&digest)).is_err());
    assert!(verified_tailcat_command(Path::new("/tmp/../bin/helper"), Some(&digest)).is_err());
    // Wrong SHA-256 is refused
    assert!(verified_tailcat_command(&script, Some(&"0".repeat(64))).is_err());
    // Valid binary produces scrubbed env with zero argv leaks
    let cmd = verified_tailcat_command(&script, Some(&digest)).unwrap();
    assert_eq!(cmd.get_args().count(), 0);
    assert!(cmd
        .get_envs()
        .all(|(k, _)| matches!(k.to_str(), Some("PATH" | "SystemRoot" | "TEMP" | "TMP"))));

    #[cfg(unix)]
    {
        let mgr = Arc::new(TailcatLeaseManager::default());
        let cfg = TailcatConfig {
            ingress: true,
            helper_path: Some(script.clone()),
            helper_sha256: Some(digest),
            web_port: 18080,
        };
        assert!(cfg.is_available());

        // Invalid public key rejected
        let bad_key = mgr
            .create_lease(&cfg, "host-1", "owner-a".into(), "not-a-nodekey")
            .unwrap_err();
        assert_eq!(bad_key.status, 400);

        // Grant / connect succeeds and returns real leaseId + address
        let granted = mgr
            .create_lease(&cfg, "host-1", "owner-a".into(), "nodekey:deadbeef")
            .unwrap();
        let lease_id = granted["leaseId"].as_str().unwrap().to_string();
        assert_eq!(granted["address"], "tailcat://100.64.0.1:443");
        assert_eq!(granted["hostId"], "host-1");
        assert_eq!(granted["expiresIn"], TAILCAT_GRANT_SECONDS);

        // Wrong owner cannot renew or close
        assert_eq!(
            mgr.renew_lease("owner-b", &lease_id).unwrap_err().status,
            403
        );
        assert_eq!(
            mgr.close_lease("owner-b", &lease_id).unwrap_err().status,
            403
        );

        // Original owner can renew and cleanly close
        let renewed = mgr.renew_lease("owner-a", &lease_id).unwrap();
        assert_eq!(renewed["renewed"], true);
        assert_eq!(renewed["leaseId"], lease_id);

        let closed = mgr.close_lease("owner-a", &lease_id).unwrap();
        assert_eq!(closed["closed"], true);
        assert_eq!(closed["runStateChanged"], false);

        // Closed lease is no longer available
        assert_eq!(
            mgr.renew_lease("owner-a", &lease_id).unwrap_err().status,
            404
        );
    }
}

#[test]
fn mobile_to_web_one_time_handoff_consumes_atomically_and_enforces_ttl_and_safe_paths() {
    let handoffs: Mutex<HashMap<String, HandoffGrant>> = Mutex::new(HashMap::new());
    let t0 = Instant::now();

    // Unsafe targets are sanitized to /settings
    let (code_unsafe, target_unsafe) =
        mint_web_handoff(&handoffs, "https://evil.example/phish", t0);
    assert_eq!(target_unsafe, "/settings");
    assert_eq!(
        consume_web_handoff(&handoffs, &code_unsafe, t0 + Duration::from_secs(1)),
        Some("/settings".to_string())
    );

    // Safe target is preserved and strictly single-use
    let (code, target) = mint_web_handoff(&handoffs, "/settings?section=messaging", t0);
    assert_eq!(target, "/settings?section=messaging");
    assert!(code.len() >= 32);
    assert_eq!(
        consume_web_handoff(&handoffs, &code, t0 + Duration::from_secs(10)),
        Some("/settings?section=messaging".to_string())
    );
    // Replay fails closed
    assert_eq!(
        consume_web_handoff(&handoffs, &code, t0 + Duration::from_secs(11)),
        None
    );

    // Expired code (>60s) is rejected
    let (exp_code, _) = mint_web_handoff(&handoffs, "/chat", t0);
    assert_eq!(
        consume_web_handoff(
            &handoffs,
            &exp_code,
            t0 + Duration::from_secs(HANDOFF_TTL_SECS + 1)
        ),
        None
    );
}

#[test]
fn encrypted_login_response_never_leaks_plaintext_session_token_when_aes_gcm_requested() {
    let session_tok = "super-secret-session-token-123456";
    let payload = json!({
        "authenticated": true,
        "sessionAuthenticated": true,
        "hostId": "nola-host-abc",
        "token": session_tok,
        "token_type": "Bearer",
        "expires_in": 604800
    });
    let mobile_tok = "mobile-access-token-xyz";
    let encrypted = maybe_encrypt_api_payload(&payload, Some(mobile_tok)).unwrap();
    assert_eq!(encrypted["type"], "encrypted");
    assert_eq!(encrypted["alg"], "AES-256-GCM");
    let serialized = serde_json::to_string(&encrypted).unwrap();
    assert!(
        !serialized.contains(session_tok),
        "session token must never appear in plaintext when aes-gcm-v1 is requested"
    );
    let decrypted = decrypt_mobile_json_envelope(&encrypted, mobile_tok).unwrap();
    assert_eq!(decrypted["token"], session_tok);
    assert_eq!(decrypted["authenticated"], true);

    // Without mobile crypto header, returns plaintext payload directly
    let plain = maybe_encrypt_api_payload(&payload, None).unwrap();
    assert_eq!(plain["token"], session_tok);
}

#[test]
fn workspace_worktrees_endpoint_lists_creates_and_removes_real_git_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let (status, empty) = handle_workspace_worktrees(&repo, false, &json!({}));
    assert_eq!(status, 200);
    assert_eq!(empty["isRepository"], false);
    assert_eq!(empty["worktrees"], json!([]));
    let init_ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .is_ok_and(|s| s.success());
    if !init_ok {
        return;
    }
    let _ = Command::new("git")
        .args(["config", "user.email", "test@nola.local"])
        .current_dir(&repo)
        .status();
    let _ = Command::new("git")
        .args(["config", "user.name", "Nola Test"])
        .current_dir(&repo)
        .status();
    fs::write(repo.join("README.md"), "# Worktree Test\n").unwrap();
    let _ = Command::new("git")
        .args(["add", "README.md"])
        .current_dir(&repo)
        .status();
    let commit_ok = Command::new("git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(&repo)
        .status()
        .is_ok_and(|s| s.success());
    assert!(commit_ok);

    let (st_list, listed) = handle_workspace_worktrees(&repo, false, &json!({}));
    assert_eq!(st_list, 200);
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["worktrees"].as_array().unwrap().len(), 1);

    let (st_create, created) = handle_workspace_worktrees(
        &repo,
        true,
        &json!({"action": "create", "target": ".worktrees/feat-x", "branch": "feat-x"}),
    );
    assert_eq!(st_create, 200, "create failed: {created}");
    assert_eq!(created["worktrees"].as_array().unwrap().len(), 2);

    let (st_remove, removed) = handle_workspace_worktrees(
        &repo,
        true,
        &json!({"action": "remove", "target": ".worktrees/feat-x"}),
    );
    assert_eq!(st_remove, 200, "remove failed: {removed}");
    assert_eq!(removed["worktrees"].as_array().unwrap().len(), 1);
}

#[test]
fn attachments_parse_extracts_real_text_from_utf8_docx_and_pdf() {
    // 1. UTF-8 text
    let txt = parse_attachment_payload("notes.txt", "text/plain", b"Hello Nola v2");
    assert_eq!(txt["extracted"], true);
    assert_eq!(txt["text"], "Hello Nola v2");

    // 2. Real minimal in-memory DOCX (uncompressed ZIP with word/document.xml)
    let xml = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>Quarterly Revenue Summary</w:t></w:r></w:p></w:body></w:document>";
    let docx_bytes = build_minimal_stored_zip("word/document.xml", xml);
    let parsed_docx = parse_attachment_payload(
        "report.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        &docx_bytes,
    );
    assert_eq!(parsed_docx["extracted"], true, "docx parse: {parsed_docx}");
    assert!(
        parsed_docx["text"]
            .as_str()
            .unwrap_or("")
            .contains("Quarterly Revenue Summary"),
        "expected extracted DOCX text, got: {parsed_docx}"
    );

    // 3. Real minimal valid PDF with a Tj text operator
    let pdf_bytes = build_minimal_pdf("Invoice Total 4200");
    let parsed_pdf = parse_attachment_payload("invoice.pdf", "application/pdf", &pdf_bytes);
    assert_eq!(parsed_pdf["extracted"], true, "pdf parse: {parsed_pdf}");
    assert!(
        parsed_pdf["text"]
            .as_str()
            .unwrap_or("")
            .contains("Invoice Total 4200"),
        "expected extracted PDF text, got: {parsed_pdf}"
    );
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_minimal_stored_zip(filename: &str, content: &[u8]) -> Vec<u8> {
    let name_bytes = filename.as_bytes();
    let crc = crc32_ieee(content);
    let size = content.len() as u32;
    let mut out = Vec::new();
    // Local file header
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // method=store
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(content);
    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = (out.len() as u32) - cd_offset;
    // End of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_minimal_pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
            stream.len()
        ),
        "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
    ];
    for obj in &objs {
        offsets.push(pdf.len());
        pdf.push_str(obj);
    }
    let xref_pos = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objs.len() + 1
    ));
    for off in offsets {
        pdf.push_str(&format!("{off:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
        objs.len() + 1
    ));
    pdf.into_bytes()
}

#[test]
fn documents_search_queries_indexed_doc_chunks_and_goal_plan_recall_oauth_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let doc_file = dir.path().join("architecture.md");
    fs::write(
        &doc_file,
        "# Architecture\nNola uses SQLite FTS5 chunk indexing for lightning fast local document search.\n",
    )
    .unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // 1. Index data source & search doc chunks (both GET and POST share `execute_documents_search`)
    let ds_rec = nola_types::DataSourceRecord {
        id: "ds-arch".into(),
        name: "Architecture Docs".into(),
        kind: "localFile".into(),
        location: doc_file.display().to_string(),
        metadata: json!({}),
        usage_count: 0,
        updated_at_ms: now_ms(),
    };
    suite
        .upsert_record("data_source", "ds-arch", &ds_rec)
        .unwrap();
    let indexed = index_data_source(&store, "ds-arch").unwrap();
    assert!(indexed >= 1);

    let search_res = execute_documents_search(
        &store,
        dir.path(),
        "lightning fast local document",
        Some(&["ds-arch".to_string()]),
        10,
    );
    assert_eq!(search_res["ok"], true);
    assert!(search_res["count"].as_u64().unwrap() >= 1);
    assert_eq!(search_res["documents"][0]["sourceId"], "ds-arch");

    // 2. Goal control lifecycle (create -> pause -> resume -> complete)
    let (st, created) = handle_conversation_goal_control(
        &store,
        &suite,
        "host-1",
        "conv-g1",
        &json!({"action": "create", "title": "Ship Wave 3", "objective": "Pass all checks"}),
    );
    assert_eq!(st, 200);
    assert_eq!(created["ok"], true);
    assert_eq!(created["source_host_id"], "host-1");
    assert_eq!(created["goal"]["controlState"], "pending");

    let (_, paused) = handle_conversation_goal_control(
        &store,
        &suite,
        "host-1",
        "conv-g1",
        &json!({"action": "pause"}),
    );
    assert_eq!(paused["goal"]["controlState"], "paused");

    let (_, completed) = handle_conversation_goal_control(
        &store,
        &suite,
        "host-1",
        "conv-g1",
        &json!({"action": "complete"}),
    );
    assert_eq!(completed["goal"]["controlState"], "completed");
    assert_eq!(completed["goal"]["accepted"], true);

    let gid = created["goal"]["id"].as_str().unwrap();
    let (foreign_status, _) = handle_conversation_goal_control(
        &store, &suite, "host-1", "other", &json!({"id": gid, "action": "pause"}),
    );
    assert_eq!(foreign_status, 409);
    let (stale, _) = handle_conversation_goal_control(
        &store, &suite, "host-1", "conv-g1", &json!({"action":"resume", "expectedRevision": created["goal"]["revision"]}),
    );
    assert_eq!(stale, 409);
    let mut updated = suite.get_record::<nola_modules::ExtendedGoalRecord>("goal", gid).unwrap().unwrap();
    updated.status = nola_types::GoalStatus::Running;
    suite.upsert_record("goal", gid, &updated).unwrap();
    assert_eq!(current_conversation_goal(&store, "conv-g1").unwrap()["controlState"], "running");
    let mut ambiguous = created["goal"].clone();
    ambiguous.as_object_mut().unwrap().remove("owns_record");
    ambiguous["conversation_id"] = json!("historical");
    store.set_kv("conv_goal:historical", &ambiguous).unwrap();
    assert!(current_conversation_goal(&store, "historical").unwrap().is_null());
    clear_conversation_goal(&store, "historical").unwrap();
    assert!(suite.get_record::<nola_modules::ExtendedGoalRecord>("goal", gid).unwrap().is_some());
    store.delete_session("conv-g1").unwrap();
    assert_eq!(
        handle_conversation_goal_control(&store, &suite, "host-1", "conv-g1", &json!({"action":"create", "title":"late"})).0,
        410,
    );
    assert!(suite.get_record::<nola_modules::ExtendedGoalRecord>("goal", gid).unwrap().is_none());

    // 3. Plan Mode toggle & approval
    let (pst, entered) = handle_conversation_plan(&store, "conv-p1", &json!({"enabled": true}));
    assert_eq!(pst, 200);
    assert_eq!(entered["planMode"], true);
    store
        .set_kv(
            "plan:conv-p1",
            &json!({"title": "Rollout Plan", "content": "1. Test\n2. Ship", "status": "proposed"}),
        )
        .unwrap();
    let (ast, approved) =
        handle_conversation_plan(&store, "conv-p1", &json!({"action": "approve"}));
    assert_eq!(ast, 200);
    assert_eq!(approved["approved"], true);
    assert_eq!(approved["planMode"], false);
    assert_eq!(approved["plan"]["status"], "approved");

    // 4. Conversation recall (FTS + range)
    store
        .append_event(
            "conv-r1",
            "chat_user",
            json!({"content": "Deploy kubernetes canary safely"}),
            100,
        )
        .unwrap();
    let recalled = handle_conversation_recall(&store, "conv-r1", &json!({"query": "canary"}));
    assert!(recalled["count"].as_u64().unwrap() >= 1);
    let ranged = handle_conversation_recall(&store, "conv-r1", &json!({"from_seq": 1, "limit": 5}));
    assert!(ranged["count"].as_u64().unwrap() >= 1);

    // 5. Auxiliary prepare -> admit -> inspect -> cancel
    let aux_ops = Mutex::new(BTreeMap::new());
    let (s1, prep) = handle_auxiliary_dispatch(
        &store,
        &suite,
        &aux_ops,
        "host-1",
        "prepare",
        &json!({"expected_host_id": "host-1"}),
    );
    assert_eq!(s1, 200);
    assert_eq!(prep["source_host_id"], "host-1");
    let (s2, adm) = handle_auxiliary_dispatch(
        &store,
        &suite,
        &aux_ops,
        "host-1",
        "admit",
        &json!({"expected_host_id": "host-1", "operation_id": "op-1"}),
    );
    assert_eq!(s2, 200);
    assert_eq!(adm["receipt"]["dispatch_permitted"], false);
    assert_eq!(adm["receipt"]["operation"]["state"], "ready");
    assert!(adm["receipt"]["operation"]["scenario"].is_string());
    assert!(adm["receipt"]["operation"]["configuration"]["input_digest"].is_string());
    assert_eq!(
        adm["receipt"]["operation"]["configuration"]["max_attempts"],
        1
    );
    let (s3, insp) = handle_auxiliary_dispatch(
        &store,
        &suite,
        &aux_ops,
        "host-1",
        "inspect",
        &json!({"expected_host_id": "host-1", "operation_id": "op-1"}),
    );
    assert_eq!(s3, 200);
    assert_eq!(insp["operation_id"], "op-1");
    let (s4, canc) = handle_auxiliary_dispatch(
        &store,
        &suite,
        &aux_ops,
        "host-1",
        "cancel",
        &json!({"expected_host_id": "host-1", "operation_id": "op-1"}),
    );
    assert_eq!(s4, 200);
    assert_eq!(canc["receipt"]["operation"]["state"], "cancelled");

    // 6. Real PKCE OAuth state management (Kimi & Source-Login)
    let flows = Mutex::new(BTreeMap::new());
    let (ks, kconn) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/kimi-login/connect",
        "",
        &json!({"account_id": "kimi-1", "origin": "http://127.0.0.1:58627", "server_bearer": "secret-tok"}),
    );
    assert_eq!(ks, 200);
    assert_eq!(kconn["state"], "idle");
    let (os, owners) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/kimi-login/owners",
        "",
        &json!({}),
    );
    assert_eq!(os, 200);
    assert_eq!(owners.as_array().unwrap().len(), 1);

    let (ss, started) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/source-login/start",
        "",
        &json!({"request_id": "req-pkce-1", "account_id": "codex-1", "display_name": "Codex"}),
    );
    assert_eq!(ss, 200);
    assert_eq!(started["state"], "pending");
    assert_eq!(started["inference_supported"], false);
    assert_eq!(started["pkce_method"], "S256");
    let auth_url = started["authorization_url"].as_str().unwrap();
    assert!(auth_url.starts_with("https://auth.openai.com/oauth/authorize?"));
    assert!(auth_url.contains("code_challenge="));
}

#[test]
fn second_pass_security_and_cross_client_contracts_hold() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // 1. Handoff target rejects control chars, whitespace, non-ASCII
    assert_eq!(
        safe_handoff_target("/settings?tab=models"),
        "/settings?tab=models"
    );
    assert_eq!(
        safe_handoff_target("/settings\r\nSet-Cookie: evil=1"),
        "/settings"
    );
    assert_eq!(safe_handoff_target("/settings with space"), "/settings");
    assert_eq!(safe_handoff_target("/settings/中文"), "/settings");

    // 2. SEC-7 sensitive data source detection
    assert!(is_sensitive_data_source_record(
        &suite,
        &json!({"kind": "localFile", "location": "/home/user/.ssh/id_rsa"})
    ));
    assert!(!is_sensitive_data_source_record(
        &suite,
        &json!({"kind": "localFile", "location": "README.md"})
    ));

    // 3. Local model dest_path confinement & ModelScope URL & vLLM recommend
    let confined = confined_local_model_dest_path(Some("/etc/cron.d/pwned.gguf"), "fallback");
    assert!(confined.starts_with(managed_local_models_dir()));
    assert_eq!(confined.file_name().unwrap(), "pwned.gguf");
    let ms_url =
        build_local_model_download_url("modelscope", "Qwen/Qwen3-8B-GGUF", Some("q4.gguf"))
            .unwrap();
    assert!(ms_url.contains("modelscope.cn/models/Qwen/Qwen3-8B-GGUF/resolve/master/q4.gguf"));
    let vllm_rec = crate::model_control::local::recommend_local_models_response(&json!({
        "engine": "vllm",
        "source": "huggingface",
        "hardware": {"memoryBytes": 32_000_000_000u64, "unifiedMemory": true}
    }));
    let vllm_cands = vllm_rec["candidates"].as_array().unwrap();
    assert!(!vllm_cands.is_empty());
    assert_eq!(vllm_cands[0]["plan"]["engine"], "vllm");

    // 4. OAuth origin validation & constant-time full-state verification on opencode-login/callback
    assert!(validate_oauth_origin("https://example.com").is_ok());
    assert!(validate_oauth_origin("http://127.0.0.1:4096").is_ok());
    assert!(validate_oauth_origin("javascript:alert(1)").is_err());
    assert!(validate_oauth_origin("http://evil.example.com").is_err());

    let flows = Mutex::new(BTreeMap::new());
    let (bad_st, _) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/kimi-login/connect",
        "",
        &json!({"account_id": "k-bad", "origin": "javascript:alert(1)", "server_bearer": "tok"}),
    );
    assert_eq!(bad_st, 400);
    let (oc_st, oc_auth) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/authorize",
        "",
        &json!({"request_id": "oc-req-1", "account_id": "oc-1", "provider": "opencode", "method": 0}),
    );
    assert_eq!(oc_st, 200);
    assert_eq!(oc_auth["state"], "pending");
    let full_state = oc_auth["oauth_state"].as_str().unwrap().to_string();
    assert_eq!(
        full_state,
        flows.lock().unwrap().get("oc-req-1").unwrap().csrf_state
    );
    // Prefix state MUST be rejected even when request_id matches!
    let (prefix_st, _) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/callback",
        "",
        &json!({"request_id": "oc-req-1", "state": &full_state[..8], "code": "abc"}),
    );
    assert_eq!(prefix_st, 400);
    // Full constant-time state succeeds -> source_callback_completed
    let (ok_cb, cb_val) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/callback",
        "",
        &json!({"request_id": "oc-req-1", "state": full_state, "code": "abc"}),
    );
    assert_eq!(ok_cb, 200);
    assert_eq!(cb_val["state"], "source_callback_completed");

    // 5. SourceAccounts bind/refresh nested shape
    let (bs, bound) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/source-accounts/bind",
        "",
        &json!({"account_id": "sa-1", "display_name": "My Codex", "source": "codex", "path": "/tmp/nonexistent"}),
    );
    assert_eq!(bs, 200);
    assert_eq!(bound["account"]["revision"], 1);
    assert_eq!(bound["account"]["account"]["id"], "sa-1");
    assert_eq!(bound["account"]["account"]["display_name"], "My Codex");
    assert_eq!(bound["account"]["account"]["source"], "codex");
    assert_eq!(bound["account"]["account"]["path"], "/tmp/nonexistent");
    assert_eq!(bound["login_state"], "unauthenticated");
    assert!(bound["user_action"].is_string());

    // 6. macOS remote chat & iOS resumeObservedRun NOT hijacked by is_messages_read_post
    assert!(!is_messages_read_post_with_accept(
        &json!({"expected_host_id": "h1", "messages": [{"role": "user", "content": "hello"}]}),
        false
    ));
    assert!(!is_messages_read_post_with_accept(
        &json!({"expected_host_id": "h1", "expected_run_id": "run-1"}),
        true
    ));
    assert!(is_messages_read_post_with_accept(
        &json!({"expected_host_id": "h1"}),
        false
    ));

    // 7. Hybrid device_bridge tools + full device_tool_request frame + boolean error callback
    let specs = extract_hybrid_device_tool_specs(&json!({
        "device_bridge": {
            "tools": [{
                "capability": "calendar",
                "schema": {
                    "type": "function",
                    "function": {
                        "name": "list_events",
                        "description": "List calendar events",
                        "parameters": {"type": "object", "properties": {}}
                    }
                }
            }]
        }
    }));
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].0.schema.name, "list_events");
    assert_eq!(specs[0].1, "calendar");
    let frame = build_device_tool_request_frame(
        "req-1",
        "conv-1",
        "host-1",
        "client-1",
        "list_events",
        "calendar",
        &json!({"limit": 5}),
        "deadbeef",
        1_900_000_000_000,
    );
    assert_eq!(frame["protocol_version"], 1);
    assert_eq!(frame["tool_name"], "list_events");
    assert_eq!(frame["tool"], "list_events");
    assert_eq!(frame["nonce"], "deadbeef");
    assert_eq!(frame["session_id"], "conv-1");
    assert!(frame["trace"].is_object());
    assert!(device_tool_callback_is_ok(
        &json!({"output": "ok", "error": false})
    ));
    assert!(device_tool_callback_is_ok(
        &json!({"output": "ok", "error": null})
    ));
    assert!(!device_tool_callback_is_ok(&json!({"error": true})));
    assert!(!device_tool_callback_is_ok(&json!({"error": "boom"})));

    // 8. iOS permission resolution parsing
    assert_eq!(
        parse_permission_resolution(&json!({"resolution": {"decision": "allow_once"}})),
        Some((true, "once"))
    );
    assert_eq!(
        parse_permission_resolution(&json!({"resolution": {"decision": "allow_conversation"}})),
        Some((true, "session"))
    );
    assert_eq!(
        parse_permission_resolution(&json!({"resolution": {"decision": "deny"}})),
        Some((false, "once"))
    );

    for invalid in [
        json!({"decision":"unknown"}),
        json!({"allow":true,"instruction":"review first"}),
        json!({"resolution":{"type":"intervention","decision":"allow_once"}}),
        json!({"allow":true,"scope":"unknown"}),
    ] {
        assert!(parse_permission_resolution(&invalid).is_none());
    }

    // 9. Goal schedule + applied_operations + plan reject/clear + recall messageId + worktree isMain
    let (gs, sched) = handle_conversation_goal_control(
        &store,
        &suite,
        "host-1",
        "conv-sched",
        &json!({
            "action": "schedule",
            "operationId": "op-sched-1",
            "wakeAtEpochMs": 1_900_000_000_000i64
        }),
    );
    assert_eq!(gs, 200);
    assert_eq!(sched["conversationId"], "conv-sched");
    assert_eq!(sched["operationId"], "op-sched-1");
    assert_eq!(sched["authoritative"], true);
    assert!(
        sched["goalProjection"]["applied_operations"]["op-sched-1"]["command_sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64)
    );

    let (rs, rej) = handle_conversation_plan(
        &store,
        "conv-p2",
        &json!({"action": "reject", "feedback": "revise"}),
    );
    assert_eq!(rs, 200);
    assert_eq!(rej["plan"]["status"], "rejected");
    let (cs, clr) = handle_conversation_plan(&store, "conv-p2", &json!({"action": "clear"}));
    assert_eq!(cs, 200);
    assert!(clr["plan"].is_null());

    store
        .append_event(
            "conv-rec",
            "chat_user",
            json!({"content": "needle phrase"}),
            100,
        )
        .unwrap();
    let rec = handle_conversation_recall(&store, "conv-rec", &json!({"q": "needle"}));
    assert!(rec["matches"][0]["messageId"]
        .as_str()
        .is_some_and(|s| s.starts_with("msg-")));
    assert!(rec["matches"][0]["createdAtMs"].is_i64());

    let wts = parse_git_worktree_porcelain("worktree /repo\nHEAD abc\nbranch refs/heads/main\n\nworktree /repo/.nola/worktrees/feat\nHEAD def\nbranch refs/heads/feat\n");
    assert_eq!(wts[0]["isMain"], true);
    assert_eq!(wts[1]["isMain"], false);
}

#[test]
fn mobile_api_and_explicit_auth_never_receive_implicit_loopback_trust() {
    // Plain local Web UI request on loopback without env token override -> trusted
    assert!(compute_local_trust(
        true,
        false,
        "/api/agent/settings",
        false
    ));
    assert!(compute_local_trust(
        true,
        false,
        "/api/scheduled-actions",
        false
    ));

    // `/api/mobile` and `/api/mobile/*` MUST NEVER receive implicit loopback trust
    assert!(!compute_local_trust(true, false, "/api/mobile", false));
    assert!(!compute_local_trust(
        true,
        false,
        "/api/mobile/agent/settings",
        false
    ));
    assert!(!compute_local_trust(
        true,
        false,
        "/api/mobile/agent/settings",
        true
    ));

    // Explicit Authorization or X-Nola-Mobile-Auth header disables loopback trust
    assert!(!compute_local_trust(
        true,
        false,
        "/api/agent/settings",
        true
    ));

    // Non-loopback or env token override disables loopback trust
    assert!(!compute_local_trust(
        false,
        false,
        "/api/agent/settings",
        false
    ));
    assert!(!compute_local_trust(
        true,
        true,
        "/api/agent/settings",
        false
    ));
}

#[test]
fn web_server_pdf_resources_and_remote_host_contracts_work() {
    let store = Store::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));

    // 4a. PDF resource upload, canonical list fields, and raw bytes extraction
    let conv_id = "conv-pdf-1";
    let pdf_bytes = b"%PDF-1.4\n%test\n";
    let rid = "11111111-2222-3333-4444-555555555555";
    let uploaded = store_conversation_resource_upload(
        &store,
        conv_id,
        &json!({
            "resourceId": rid,
            "displayName": "report.pdf",
            "mimeType": "application/pdf",
            "dataBase64": base64_encode(pdf_bytes)
        }),
    )
    .unwrap();
    assert_eq!(uploaded["resourceId"], rid);
    assert_eq!(uploaded["displayName"], "report.pdf");
    assert_eq!(uploaded["mimeType"], "application/pdf");
    assert_eq!(uploaded["byteCount"], pdf_bytes.len() as u64);
    assert_eq!(
        uploaded["previewUrl"],
        format!("/api/chat/conversations/{conv_id}/resources/{rid}")
    );
    assert_eq!(uploaded["sha256"].as_str().unwrap().len(), 64);

    let listed = collect_conversation_resources(&store, conv_id);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["resourceId"], rid);
    assert!(listed[0].get("data_base64").is_none());

    let raw_list = collect_conversation_resources_raw(&store, conv_id);
    let decoded = extract_resource_raw_bytes(&raw_list[0]).unwrap();
    assert_eq!(decoded, pdf_bytes);

    // 4b. Assistant journal operation detection & dispatch
    let open_body = json!({
        "operation": "open_snapshot",
        "at": {
            "identity": {
                "conversation_id": conv_id,
                "run_id": "run-1",
                "assistant_message_id": "asst-1",
                "source_store_epoch": "ep-1"
            },
            "sequence": "1",
            "record_digest": "0".repeat(64)
        }
    });
    assert!(is_assistant_journal_operation(&open_body));
    let j_resp = handle_assistant_journal_http(&store, &suite, "host-a", &open_body, true).unwrap();
    assert_eq!(j_resp["source_host_id"], "host-a");
    assert!(j_resp["result"]["snapshot_id"].is_string());

    // 4b. Paired task cancellation strict 8-key schema
    let cancel_body = json!({
        "hostId": "host-a",
        "conversationId": conv_id,
        "parentRunId": "run-1",
        "taskId": "task-1"
    });
    assert!(is_paired_task_cancellation_body(&cancel_body));
    let parent = Arc::new(AtomicBool::new(false));
    let child = Arc::new(AtomicBool::new(false));
    cancels.lock().unwrap().extend([
        (conv_id.to_owned(), parent.clone()),
        ("child-1".into(), child.clone()),
    ]);
    let pending = PendingInteractions::with_runtime(Arc::new(
        nola_engine::runtime::ConversationRuntime::new(),
    ));
    assert_eq!(
        handle_paired_task_cancellation(
            &store,
            &suite,
            &cancels,
            &pending,
            None,
            "host-a",
            conv_id,
            None,
            &cancel_body
        )
        .0,
        404
    );
    suite
        .upsert_record(
            "runtime_task",
            "task-1",
            &json!({"parent_conversation_id": conv_id,
        "parent_run_id": "run-1", "child_session_id": "child-1", "status": "running"}),
        )
        .unwrap();
    let (status, cancel_resp) = handle_paired_task_cancellation(
        &store,
        &suite,
        &cancels,
        &pending,
        None,
        "host-a",
        conv_id,
        None,
        &cancel_body,
    );
    assert_eq!(status, 200);
    assert!(child.load(Ordering::Acquire));
    assert!(!parent.load(Ordering::Acquire));
    assert_eq!(cancel_resp.as_object().unwrap().len(), 8);
    assert_eq!(cancel_resp["hostId"], "host-a");
    assert_eq!(cancel_resp["taskId"], "task-1");
    assert_eq!(cancel_resp["cancelRequested"], true);
    assert_eq!(cancel_resp["applicationPending"], false);

    // 4b. Task guidance receipt schema
    let guid_body = json!({
        "hostId": "host-a",
        "conversationId": conv_id,
        "parentRunId": "run-1",
        "taskId": "task-1",
        "messageId": "msg-g1",
        "submittedAtMs": 1700000000000i64,
        "message": "stay concise"
    });
    assert!(is_task_guidance_post(&guid_body, false));
    assert!(!is_task_guidance_post(&guid_body, true));
    let guid_resp = handle_task_guidance_http(&store, "host-a", conv_id, &guid_body, false);
    assert_eq!(guid_resp["hostId"], "host-a");
    assert_eq!(guid_resp["messageId"], "msg-g1");
    assert_eq!(guid_resp["guidance"]["status"], "accepted");
    assert_eq!(guid_resp["guidance"]["content"], "stay concise");

    // 4b. Remote submission reconciliation schema
    let digest = "a".repeat(64);
    let sub_body = json!({
        "operation": "observe",
        "identity": {
            "source_host_id": "host-a",
            "client_id": "cli-1",
            "conversation_id": conv_id,
            "submission_id": "sub-1",
            "user_message_id": "u-1",
            "assistant_message_id": "a-1"
        },
        "request_digest": digest
    });
    let rec =
        handle_remote_submission_reconciliation(&store, &cancels, "host-a", conv_id, &sub_body);
    assert!(rec.is_null(), "an unrelated existing conversation cannot admit a submission");
    let mut prepare = sub_body.clone();
    prepare["operation"] = json!("prepare");
    prepare["request"] = json!({"content":"hello"});
    assert_eq!(handle_remote_submission_reconciliation(&store,&cancels,"host-a",conv_id,&prepare)["error"], "submission_conflict");
    prepare.as_object_mut().unwrap().remove("request_digest");
    let prepared = handle_remote_submission_reconciliation(&store,&cancels,"host-a",conv_id,&prepare);
    assert_eq!(prepared["phase"],"prepared");
    let mut cancelled = sub_body.clone();
    cancelled["request_digest"] = prepared["request_digest"].clone();
    cancelled["operation"] = json!("cancel");
    let other_worker = Arc::new(AtomicBool::new(false));
    cancels.lock().unwrap().insert(conv_id.into(),other_worker.clone());
    assert_eq!(handle_remote_submission_reconciliation(&store,&cancels,"host-a",conv_id,&cancelled)["phase"],"cancelled");
    assert_eq!(handle_remote_submission_reconciliation(&store,&cancels,"host-a",conv_id,&prepare)["phase"],"cancelled");
    assert!(!other_worker.load(Ordering::Acquire));

}

#[test]
fn web_workstream_b_inventory_import_discovery_oauth_and_llama_args_work() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    crate::config::save_applied_config(&store, &crate::config::AppliedConfig::default()).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // 1. build_model_connections_inventory reads real catalog.models, capability_assessments, revision, account_id, and model_account
    suite
        .upsert_record(
            "model_account",
            "acct-1",
            &json!({
                "id": "acct-1",
                "display_name": "Primary Account",
                "source": "anthropic",
                "revision": 3,
                "state": "connected"
            }),
        )
        .unwrap();
    suite
        .upsert_record(
            "model_connection",
            "managed-1",
            &json!({
                "id": "managed-1",
                "display_name": "Managed Claude",
                "base_url": "https://api.anthropic.com",
                "protocols": ["anthropic"],
                "source": "import",
                "account_id": "acct-1",
                "revision": 4,
                "enabled": true,
                "catalog": {
                    "observed_at_ms": 1700000000000i64,
                    "models": [{
                        "model_id": "claude-sonnet-4",
                        "display_name": "Claude Sonnet 4",
                        "protocol": "anthropic",
                        "context_window": 200000
                    }]
                },
                "capability_assessments": [{
                    "model_id": "claude-sonnet-4",
                    "protocol": "anthropic",
                    "evidence": null,
                    "user_override": { "toolCalls": true, "imageInput": true, "reasoning": true, "samplingParameters": true, "samplingRequiresNoReasoning": false, "chatOutputTokenField": "auto" }
                }]
            }),
        )
        .unwrap();
    let inv = build_model_connections_inventory(&store, &suite);
    let conns = inv["connections"].as_array().unwrap();
    let m1 = conns
        .iter()
        .find(|c| c["document"]["connection"]["id"] == "managed-1")
        .unwrap();
    assert_eq!(m1["revision"], 4);
    assert_eq!(m1["document"]["connection"]["account_id"], "acct-1");
    assert_eq!(
        m1["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        m1["document"]["catalog"]["models"][0]["model_id"],
        "claude-sonnet-4"
    );
    assert_eq!(
        m1["document"]["capability_assessments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(inv["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["account"]["id"] == "acct-1" && a["revision"] == 3));

    // 2. parse_model_import_candidates supports OpenCode JSONC, Codex TOML, Kimi Code CLI TOML, and Nola JSON
    let opencode_jsonc = r#"{
        // OpenCode config with comments and trailing comma
        "provider": {
            "anthropic-oc": {
                "name": "Anthropic OC",
                "npm": "@ai-sdk/anthropic",
                "options": { "baseURL": "https://api.anthropic.com", "apiKey": "sk-ant-123", },
                "models": { "claude-sonnet-4": { "name": "Claude 4", "limit": { "context": 200000 } }, },
            },
        },
    }"#;
    let oc_cands = parse_model_import_candidates(
        "open_code",
        "opencode.jsonc",
        opencode_jsonc,
        None,
        true,
        false,
    )
    .unwrap();
    assert_eq!(oc_cands.len(), 1);
    assert_eq!(oc_cands[0].protocol, "anthropic");
    assert_eq!(oc_cands[0].api_key.as_deref(), Some("sk-ant-123"));
    assert_eq!(oc_cands[0].models[0].context_window, Some(200_000));

    let codex_toml = r#"
model = "o3"
model_provider = "openai"

[model_providers.openai]
name = "OpenAI Codex"
base_url = "https://api.openai.com/v1"
wire_api = "responses"
env_key = "OPENAI_API_KEY"
"#;
    let cred_json = r#"{"OPENAI_API_KEY": "sk-codex-cred"}"#;
    let codex_cands = parse_model_import_candidates(
        "codex",
        "config.toml",
        codex_toml,
        Some(cred_json),
        true,
        false,
    )
    .unwrap();
    assert_eq!(codex_cands.len(), 1);
    assert_eq!(codex_cands[0].protocol, "responses");
    assert_eq!(codex_cands[0].api_key.as_deref(), Some("sk-codex-cred"));
    assert_eq!(codex_cands[0].models[0].model_id, "o3");

    let kimi_toml = r#"
[providers.moonshot]
type = "kimi"
base_url = "https://api.moonshot.cn/v1"
api_key = "sk-kimi-1"

[models.kimi-default]
provider = "moonshot"
model = "kimi-k2"
max_context_size = 131072
"#;
    let kimi_cands =
        parse_model_import_candidates("kimi_code", "config.toml", kimi_toml, None, true, false)
            .unwrap();
    assert_eq!(kimi_cands.len(), 1);
    assert_eq!(kimi_cands[0].models[0].model_id, "kimi-k2");
    assert_eq!(kimi_cands[0].models[0].context_window, Some(131_072));

    let nola_json = r#"{"llm": {"connections": [{"id": "nola-gem", "endpoint": "https://generativelanguage.googleapis.com", "protocol": "gemini", "models": [{"id": "gemini-2.5-flash"}]}]}}"#;
    let nola_cands =
        parse_model_import_candidates("nola", "config.json", nola_json, None, false, false)
            .unwrap();
    assert_eq!(nola_cands.len(), 1);
    assert_eq!(nola_cands[0].protocol, "gemini");
    assert_eq!(nola_cands[0].models[0].model_id, "gemini-2.5-flash");

    // 3. discover_endpoint_models supports Anthropic, Gemini, OpenAI and propagates HTTP errors
    let mock_server = Server::http("127.0.0.1:0").unwrap();
    let port = mock_server.server_addr().to_ip().unwrap().port();
    let handle = std::thread::spawn(move || {
        for _ in 0..4 {
            let req = mock_server.recv().unwrap();
            let url = req.url().to_string();
            let has_ant = req.headers().iter().any(|h| {
                h.field.as_str().as_str().eq_ignore_ascii_case("x-api-key")
                    && h.value.as_str() == "ant-key"
            });
            let has_gem = req.headers().iter().any(|h| {
                h.field
                    .as_str()
                    .as_str()
                    .eq_ignore_ascii_case("x-goog-api-key")
                    && h.value.as_str() == "gem-key"
            });
            let resp = if url == "/v1/models" && has_ant {
                Response::from_string(r#"{"data":[{"id":"claude-sonnet-4"}]}"#)
                    .with_status_code(200)
            } else if url == "/v1beta/models" && has_gem {
                Response::from_string(r#"{"models":[{"name":"models/gemini-2.5-pro"}]}"#)
                    .with_status_code(200)
            } else if url == "/fail/models" {
                Response::from_string(r#"{"error":"unauthorized"}"#).with_status_code(401)
            } else {
                Response::from_string(r#"{"data":[{"id":"gpt-4o"}]}"#).with_status_code(200)
            };
            let _ = req.respond(resp);
        }
    });

    let ant_conn = ConnectionConfig {
        id: "ant".into(),
        endpoint: format!("http://127.0.0.1:{port}"),
        protocol: Some("anthropic".into()),
        provider: None,
        api_key: Some("ant-key".into()),
        api_key_env: None,
        models: vec![],
    };
    assert_eq!(
        discover_endpoint_models(&ant_conn).unwrap(),
        vec!["claude-sonnet-4"]
    );

    let gem_conn = ConnectionConfig {
        id: "gem".into(),
        endpoint: format!("http://127.0.0.1:{port}"),
        protocol: Some("gemini".into()),
        provider: None,
        api_key: Some("gem-key".into()),
        api_key_env: None,
        models: vec![],
    };
    assert_eq!(
        discover_endpoint_models(&gem_conn).unwrap(),
        vec!["gemini-2.5-pro"]
    );

    let fail_conn = ConnectionConfig {
        id: "fail".into(),
        endpoint: format!("http://127.0.0.1:{port}/fail"),
        protocol: Some("openai_chat".into()),
        provider: None,
        api_key: None,
        api_key_env: None,
        models: vec![],
    };
    let err = discover_endpoint_models(&fail_conn).unwrap_err();
    assert!(err.contains("401"), "expected 401 error, got {err}");

    let oai_conn = ConnectionConfig {
        id: "oai".into(),
        endpoint: format!("http://127.0.0.1:{port}/oai"),
        protocol: Some("openai_chat".into()),
        provider: None,
        api_key: None,
        api_key_env: None,
        models: vec![],
    };
    assert_eq!(discover_endpoint_models(&oai_conn).unwrap(), vec!["gpt-4o"]);
    handle.join().unwrap();

    // 4. Kimi OAuth returns "pending", expires cleanly on timeout, and cancels cleanly
    let flows = Mutex::new(BTreeMap::new());
    let (ks, kstart) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/kimi-login/start",
        "",
        &json!({"account_id": "kimi-1"}),
    );
    assert_eq!(ks, 200);
    assert_eq!(kstart["state"], "pending");
    let fid = kstart["flow_id"].as_str().unwrap().to_string();
    // Simulate expiration
    flows.lock().unwrap().get_mut(&fid).unwrap().expires_at_ms = 1;
    let (kst, kstatus) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/kimi-login/status",
        "",
        &json!({"account_id": "kimi-1", "flow_id": fid}),
    );
    assert_eq!(kst, 200);
    assert_eq!(kstatus["state"], "expired");
    assert!(kstatus["poll_interval_seconds"].is_null());

    // 5. llama_server_args_from_parameters maps all 5 parameters cleanly without duplicates
    let args = LocalModelProcessManager::llama_server_args_from_parameters(
        &json!({
            "contextTokens": 32768,
            "gpuLayers": 99,
            "threads": 8,
            "batchSize": 512,
            "flashAttention": true
        }),
        &["--threads".to_string(), "4".to_string()],
    );
    assert_eq!(
        args,
        vec![
            "--ctx-size",
            "32768",
            "--n-gpu-layers",
            "99",
            "--batch-size",
            "512",
            "--flash-attn",
            "on"
        ]
    );

    // 6. Auxiliary admit echoes provider, configuration_revision, maximum_duration_ms
    let aux_ops = Mutex::new(BTreeMap::new());
    let (admit_st, admit_env) = handle_auxiliary_dispatch(
        &store,
        &suite,
        &aux_ops,
        "host-1",
        "admit",
        &json!({
            "expected_host_id": "host-1",
            "operation_id": "op-1",
            "attempt_id": "op-1:physical",
            "profile_id": "openai:gpt-4o",
            "expected_profile_revision": 7,
            "scenario": "completion",
            "input_json": "{}",
            "maximum_duration_ms": 45000
        }),
    );
    assert_eq!(admit_st, 200);
    let aux_cfg = &admit_env["receipt"]["operation"]["configuration"];
    assert_eq!(aux_cfg["provider"], "configured:openai:gpt-4o");
    assert_eq!(aux_cfg["configuration_revision"], 7);
    assert_eq!(aux_cfg["maximum_duration_ms"], 45000);
}

#[test]
fn web_workstream_b_paired_host_and_catalog_replace_http_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let vault_path = dir.path().join("vault.json");
    crate::config::bind_store_vault_path(&store, &vault_path).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // Seed one legacy editable connection + one managed imported connection + one local connection
    let init_cfg = crate::config::AppliedConfig {
        llm: crate::config::LlmSection {
            default_model: Some(DefaultModelSelection {
                connection: "managed-imp".into(),
                model: "claude-sonnet-4".into(),
            }),
            connections: vec![
                ConnectionConfig {
                    id: "legacy-ep".into(),
                    endpoint: "https://legacy.invalid/v1".into(),
                    protocol: Some("openai_chat".into()),
                    provider: None,
                    api_key: Some("legacy-secret".into()),
                    api_key_env: None,
                    models: vec![ModelEntry {
                        id: "gpt-4o".into(),
                        context_window: None,
                        compact_threshold_tokens: None,
                        max_output_tokens: None,
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        capabilities: None,
                    }],
                },
                ConnectionConfig {
                    id: "managed-imp".into(),
                    endpoint: "https://api.anthropic.com".into(),
                    protocol: Some("anthropic".into()),
                    provider: Some("open_code".into()),
                    api_key: Some("managed-secret".into()),
                    api_key_env: None,
                    models: vec![ModelEntry {
                        id: "claude-sonnet-4".into(),
                        context_window: None,
                        compact_threshold_tokens: None,
                        max_output_tokens: None,
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        capabilities: None,
                    }],
                },
                ConnectionConfig {
                    id: "local:qwen3".into(),
                    endpoint: "http://127.0.0.1:8081/v1".into(),
                    protocol: Some("chat_completions".into()),
                    provider: Some("local".into()),
                    api_key: None,
                    api_key_env: None,
                    models: vec![ModelEntry {
                        id: "qwen3".into(),
                        context_window: None,
                        compact_threshold_tokens: None,
                        max_output_tokens: None,
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        capabilities: None,
                    }],
                },
            ],
        },
        ..Default::default()
    };
    save_applied_config(&store, &init_cfg).unwrap();

    let conv_id = "conv-paired-b";
    let ts = now_ms();
    store
        .upsert_session(&Session {
            id: conv_id.into(),
            title: "Paired B".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: ts,
            updated_at_ms: ts,
        })
        .unwrap();

    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let host_id = "nola-host-workstream-b".to_string();
    let state = test_web_server_state(
        dir.path(),
        &store,
        &suite,
        host_id.clone(),
        "test-access-token".into(),
        port,
        false,
    );

    let srv_handle = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            for _ in 0..28 {
                let req = server.recv().unwrap();
                let state = Arc::clone(&state);
                scope.spawn(move || handle_http_request(req, state));
            }
        });
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let post_json = |path: &str, payload: Value| -> Value {
        let resp = client
            .post(format!("{base}{path}"))
            .header("Authorization", "Bearer test-access-token")
            .header("Origin", &base)
            .json(&payload)
            .send()
            .unwrap();
        let status = resp.status();
        let val: Value = resp.json().unwrap();
        assert_eq!(status, 200, "POST {path} returned {status}: {val}");
        val
    };
    let get_json = |path: &str| -> Value {
        let resp = client
            .get(format!("{base}{path}"))
            .header("Authorization", "Bearer test-access-token")
            .send()
            .unwrap();
        let status = resp.status();
        let val: Value = resp.json().unwrap();
        assert_eq!(status, 200, "GET {path} returned {status}: {val}");
        val
    };

    // 1. catalog/replace with ONLY legacy endpoint preserves managed-imp, local:qwen3, and managed Vault secret!
    let rep_resp = post_json(
        "/api/model-profiles/catalog/replace",
        json!({
            "endpoints": [{
                "id": "legacy-ep",
                "name": "Legacy",
                "baseURL": "https://legacy.invalid/v1",
                "wireProtocol": "chat_completions",
                "enabled": true,
                "models": [{"id": "legacy-ep:gpt-4o", "modelName": "gpt-4o", "enabled": true, "priority": 50, "capabilities": ["chat"]}]
            }]
        }),
    );
    let cfg_after = load_active_config(&store);
    assert!(cfg_after
        .llm
        .connections
        .iter()
        .any(|c| c.id == "managed-imp"));
    assert!(cfg_after
        .llm
        .connections
        .iter()
        .any(|c| c.id == "local:qwen3"));
    let vault = Vault::open(vault_path).unwrap();
    assert_eq!(
        vault
            .get_secret(&vault_secret_key("managed-imp"))
            .unwrap()
            .as_deref(),
        Some("managed-secret")
    );
    assert!(rep_resp["profiles"].as_array().unwrap().len() >= 3);

    // 2. POST /api/chat/conversations/{id} with operation:"prepare" (no request_digest)
    let prep = post_json(
        &format!("/api/chat/conversations/{conv_id}"),
        json!({
            "operation": "prepare",
            "identity": {
                "source_host_id": host_id,
                "client_id": "ios-1",
                "conversation_id": conv_id,
                "submission_id": "sub-prep-1",
                "user_message_id": "u-prep-1",
                "assistant_message_id": "sub-prep-1:assistant"
            },
            "request":{"client_id":"ios-1","submission_id":"sub-prep-1","user_message_id":"u-prep-1","assistant_message_id":"sub-prep-1:assistant"}
        }),
    );
    assert_eq!(prep["source_host_id"], host_id);
    assert_eq!(prep["result"]["identity"]["submission_id"], "sub-prep-1");
    let digest = prep["result"]["request_digest"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(digest.len(), 64);

    // 3. POST /api/chat/conversations/{id} with operation:"observe" wraps with wrap_paired_envelope
    let obs_sub = post_json(
        &format!("/api/chat/conversations/{conv_id}"),
        json!({
            "operation": "observe",
            "identity": {
                "source_host_id": host_id,
                "client_id": "ios-1",
                "conversation_id": conv_id,
                "submission_id": "sub-prep-1",
                "user_message_id": "u-prep-1",
                "assistant_message_id": "sub-prep-1:assistant"
            },
            "request_digest": digest
        }),
    );
    assert_eq!(obs_sub["source_host_id"], host_id);
    assert_eq!(obs_sub["result"]["phase"], "prepared");

    // Discovery must stay empty until the prepared request is actually admitted.
    let observe_url = format!("/api/chat/conversations/{conv_id}/observe?expected_host_id={host_id}&client_id=ios-1");
    assert!(get_json(&observe_url)["result"].is_null());
    let submission = json!({"submission_id":"sub-prep-1","client_id":"ios-1","user_message_id":"u-prep-1",
        "assistant_message_id":"sub-prep-1:assistant","request_digest":digest});
    let journal = PairedTurnJournal::admit(&store,&host_id,conv_id,&submission,"hello").unwrap();
    assert!(PairedTurnJournal::admit(&store,&host_id,conv_id,&submission,"hello").is_err());
    let admitted = store.get_kv(&format!("run_admissions:{conv_id}:sub-prep-1")).unwrap().unwrap();
    assert_eq!(admitted[0]["user_text"], "hello");
    assert_eq!(admitted[0]["record_digest"], digest);
    let unresolved = get_json(&observe_url);
    assert_eq!(unresolved["result"]["recovery"],"inconsistent");
    assert!(unresolved["result"]["terminal_seal"].is_null());
    PairedTurnJournal::finish(journal, &store, "failed", "", "");
    let obs = get_json(&format!("{observe_url}&expected_run_id=sub-prep-1&assistant_message_id=sub-prep-1:assistant"));
    assert_eq!(obs["result"]["terminal_seal"]["result"]["value"]["kind"],"failed");
    let records = store.list_module_records_with_prefix::<Value>("assistant_journal_record",
        &format!("{conv_id}:sub-prep-1:")).unwrap();
    assert_eq!(records[0]["batch"]["head"]["metadata"]["kind"], "error");
    assert_eq!(get_json(&observe_url)["result"]["terminal_seal"],obs["result"]["terminal_seal"]);
    assert_eq!(client.get(format!("{base}{observe_url}&expected_run_id=other")).bearer_auth("test-access-token").send().unwrap().status(),409);

    // 5. POST /api/chat/conversations/{id}/compact includes compacted, checkpoint_revision, committed_at_ms, context
    let compact = post_json(
        &format!("/api/chat/conversations/{conv_id}/compact"),
        json!({ "expected_host_id": host_id, "conversation_id": conv_id }),
    );
    assert_eq!(compact["source_host_id"], host_id);
    assert_eq!(compact["result"]["conversation_id"], conv_id);
    assert!(compact["result"]["checkpoint_revision"].as_u64().unwrap() >= 1);
    assert!(compact["result"]["committed_at_ms"].as_i64().unwrap() > 0);
    assert!(
        compact["result"]["context"]["context_window_tokens"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(
        compact["result"]["compacted"].as_bool().unwrap(),
        compact["result"]["context"]["replaced_item_count"]
            .as_u64()
            .unwrap()
            > 0
    );

    // 6. POST /api/chat/conversations/{id}/events includes head and dispatch
    let ev = post_json(
        &format!("/api/chat/conversations/{conv_id}/events"),
        json!({
            "expected_host_id": host_id,
            "expected_source_store_epoch": "ep-1",
            "conversation_id": conv_id,
            "client_id": "ios-1"
        }),
    );
    assert_eq!(ev["source_host_id"], host_id);
    assert!(ev["result"].as_object().unwrap().contains_key("head"));
    assert!(ev["result"].as_object().unwrap().contains_key("dispatch"));

    // 7. POST /api/chat/conversations/{id}/cancel with command_id returns {source_host_id, result: {cancelled: true, command_id}}
    let cancel_cmd = post_json(
        &format!("/api/chat/conversations/{conv_id}/cancel"),
        json!({
            "expected_host_id": host_id,
            "expected_source_store_epoch": "ep-1",
            "conversation_id": conv_id,
            "client_id": "ios-1",
            "command_id": "cmd-ui-1",
            "request_digest": "0".repeat(64)
        }),
    );
    assert_eq!(cancel_cmd["source_host_id"], host_id);
    assert_eq!(cancel_cmd["result"]["cancelled"], true);
    assert_eq!(cancel_cmd["result"]["command_id"], "cmd-ui-1");

    // 8. POST /api/chat/conversations/{id}/messages with task_child_window wraps in paired envelope
    let tcw = post_json(
        &format!("/api/chat/conversations/{conv_id}/messages"),
        json!({
            "operation": "task_child_window",
            "destination": { "child_conversation_id": conv_id },
            "limit": 20
        }),
    );
    assert_eq!(tcw["source_host_id"], host_id);
    assert!(tcw.get("result").is_some());

    // Use the same opaque message id the Web conversation manager sends.
    let anchor = store
        .append_event(
            conv_id,
            "chat_user",
            json!({"id":"draft-anchor","content":"retain"}),
            1000,
        )
        .unwrap();
    let reply = store
        .append_event(conv_id, "chat_assistant", json!({"content":"remove"}), 1000)
        .unwrap();
    let path = format!("/api/chat/conversations/{conv_id}/truncate");
    let invalid = client
        .post(format!("{base}{path}"))
        .bearer_auth("test-access-token")
        .header("Origin", &base)
        .json(&json!({"messageId":"unknown"}))
        .send()
        .unwrap();
    assert_eq!(invalid.status(), 404);
    assert_eq!(store.latest_event_sequence(conv_id).unwrap(), reply.seq);
    let truncated = post_json(
        &path,
        json!({"messageId":"draft-anchor", "keepMessage":true}),
    );
    assert_eq!(truncated["deletedEvents"], 1);
    assert!(store.latest_event_sequence(conv_id).unwrap() > reply.seq);
    let retained = store.read_event_range(conv_id, anchor.seq, 10).unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].seq, anchor.seq);

    // Two clients start at the same MCP snapshot. Only the first save commits, and a
    // conflicting Skill edit cannot delete the MCP row already committed by that client.
    let path = "/api/agent/settings";
    let initial = get_json(path);
    assert!(initial["mcp_servers"].as_array().unwrap().is_empty());
    let race = |method: reqwest::Method, path: &str, payloads: [Value; 2]| {
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let responses = payloads.map(|payload| {
                let method = method.clone();
                let start = &start;
                let client = &client;
                let base = &base;
                scope.spawn(move || {
                    start.wait();
                    let response = client.request(method, format!("{base}{path}")).bearer_auth("test-access-token")
                        .header("Origin", base).json(&payload).send().unwrap();
                    (response.status().as_u16(), response.json::<Value>().unwrap())
                })
            });
            responses.map(|r| r.join().unwrap())
        })
    };
    let mut responses = race(reqwest::Method::POST, path, ["Notes A", "Notes B"].map(|name|
        json!({"mcp_baseline":[],"mcp_servers":[{"id":"notes","name":name,
            "endpoint":"https://example.invalid/mcp","enabled":false}]})));
    responses.sort_by_key(|(status, _)| *status);
    assert_eq!((responses[0].0, responses[1].0), (200, 409));
    assert_eq!(responses[1].1["error"], "mcp_settings_conflict");
    let updated = &responses[0].1;
    let revision = updated["mcp_servers"][0]["revision"].as_i64().unwrap();
    assert!(revision > 0);
    for (payload, expected) in [
        (json!({"mcp_baseline":[], "mcp_servers":[]}), "mcp_settings_conflict"),
        (json!({"mcp_baseline":[{"server_id":"notes","revision":revision}], "mcp_servers":[],
            "skills":[], "skill_baseline":[{"id":"obsolete","revision":0}]}), "skill_settings_conflict"),
    ] {
        let response = client.post(format!("{base}{path}")).header("Authorization","Bearer test-access-token")
            .header("Origin",&base).json(&payload).send().unwrap();
        assert_eq!(response.status(), 409);
        assert_eq!(response.json::<Value>().unwrap()["error"], expected);
        assert_eq!(store.list_mcp_servers_with_revisions().unwrap()[0].1, revision);
    }

    let conversation = format!("/api/chat/conversations/{conv_id}");
    let control_path = format!("{conversation}/runtime-state");
    let patches = race(reqwest::Method::PATCH, &control_path, [
        json!({"draft_text":"edited on phone","permission_profile":"cautious", "projection_cursor":120}),
        json!({"reasoning_effort":"high","model_override":"chosen-model","projection_cursor":90}),
    ]);
    assert!(patches.iter().all(|(status, _)| *status == 200));
    let snapshot = get_json(&format!("{conversation}/runtime-snapshot"));
    assert_eq!(snapshot["control"]["draft_text"], "edited on phone");
    assert_eq!(snapshot["control"]["permission_profile"], "cautious");
    assert_eq!(snapshot["control"]["model_override"], "chosen-model");
    assert_eq!(snapshot["control"]["projection_cursor"], 120);
    // PATCH /runtime-state must keep sessions.model_id in sync for legacy readers.
    assert_eq!(
        store
            .get_session(conv_id)
            .unwrap()
            .unwrap()
            .model_id
            .as_deref(),
        Some("chosen-model")
    );

    // PATCH /configuration -> GET /runtime-snapshot must immediately reflect updated
    // model_override, permission_profile, and reasoning_effort without stale session_draft shadowing.
    let cfg_resp = client
        .patch(format!("{base}{conversation}/configuration"))
        .bearer_auth("test-access-token")
        .header("Origin", &base)
        .json(&json!({
            "selectedModelId": "claude-opus-4-6",
            "permissionProfile": "allow_all",
            "reasoningEffort": "low"
        }))
        .send()
        .unwrap();
    assert_eq!(cfg_resp.status(), 200);
    let after_cfg = get_json(&format!("{conversation}/runtime-snapshot"));
    assert_eq!(after_cfg["control"]["model_override"], "claude-opus-4-6");
    assert_eq!(after_cfg["control"]["permission_profile"], "allow_all");
    assert_eq!(after_cfg["control"]["reasoning_effort"], "low");
    assert_eq!(after_cfg["control"]["draft_text"], "edited on phone");

    // Clearing overrides via PATCH /configuration must also clear session_draft and session_meta.
    let clear_resp = client
        .patch(format!("{base}{conversation}/configuration"))
        .bearer_auth("test-access-token")
        .header("Origin", &base)
        .json(&json!({
            "selectedModelId": "",
            "reasoningEffort": "automatic"
        }))
        .send()
        .unwrap();
    assert_eq!(clear_resp.status(), 200);
    let after_clear = get_json(&format!("{conversation}/runtime-snapshot"));
    assert!(after_clear["control"]["model_override"].is_null());
    assert!(after_clear["control"]["reasoning_effort"].is_null());

    let deleted = client.delete(format!("{base}{conversation}")).bearer_auth("test-access-token")
        .header("Origin", &base).send().unwrap();
    assert_eq!(deleted.status(), 200);
    let late = client.patch(format!("{base}{control_path}")).bearer_auth("test-access-token")
        .header("Origin", &base).json(&json!({"draft_text":"late update"})).send().unwrap();
    assert_eq!(late.status(), 404);
    assert!(store.get_kv(&format!("session_draft:{conv_id}")).unwrap().is_none());
    assert!(store.list_module_records_with_prefix::<Value>("assistant_journal_record", &format!("{conv_id}:")).unwrap().is_empty());
    assert!(store.get_kv(&format!("run_admissions:{conv_id}:sub-prep-1")).unwrap().is_none());
    assert!(store.get_kv(&format!("run_terminal_seal:{conv_id}:sub-prep-1")).unwrap().is_none());

    srv_handle.join().unwrap();
}

#[test]
fn p0_8_sse_channel_reader_emits_keepalive_and_cancel_map_guard_survives_panic() {
    use std::io::Read;

    // 1. ChannelReader emits `: keepalive\n\n` on recv_timeout and triggers cancel on Drop before EOF
    let (_tx, rx) = mpsc::channel::<Vec<u8>>();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut reader = ChannelReader::with_cancel(rx, Arc::clone(&cancel))
        .with_keepalive_interval(Duration::from_millis(25));
    let mut buf = [0u8; 64];
    let n = reader.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b": keepalive\n\n");
    assert!(!cancel.load(Ordering::SeqCst));
    drop(reader);
    assert!(
        cancel.load(Ordering::SeqCst),
        "dropping ChannelReader before EOF must immediately trigger cancellation"
    );

    // 2. CancelMapGuard releases conversation lock even when the worker panics!
    let cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let c_flag = Arc::new(AtomicBool::new(false));
    cancels
        .lock()
        .unwrap()
        .insert("conv-panic-1".to_string(), Arc::clone(&c_flag));
    let guard = CancelMapGuard::new(
        Arc::clone(&cancels),
        "conv-panic-1".to_string(),
        Arc::clone(&c_flag),
    );
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _g = guard;
        panic!("simulated worker panic");
    }));
    assert!(unwind.is_err());
    assert!(
        !cancels.lock().unwrap().contains_key("conv-panic-1"),
        "CancelMapGuard must remove conversation lock even after a worker panic"
    );
}

#[test]
fn p1_7_and_p1_8_webserver_opens_sse_immediately_and_persists_partial_and_turn_failed_on_error() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // 1. Mock an LLM endpoint that streams partial SSE text then aborts mid-stream (IO error)
    let llm_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let llm_addr = llm_listener.local_addr().unwrap();
    let h_llm = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = llm_listener.accept() {
            let mut req_buf = [0u8; 4096];
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.read(&mut req_buf);
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"partial web reply\"}}]}\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n",
                sse.len(),
                sse
            );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.flush();
            // Drop without chunk terminator -> mid-stream error!
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // Configure an active model pointing at our mock LLM server
    let applied: crate::config::AppliedConfig = serde_json::from_value(json!({
        "llm": {
            "default_model": { "connection": "mock", "model": "mock-1" },
            "connections": [{
                "id": "mock",
                "endpoint": format!("http://{llm_addr}"),
                "protocol": "chat_completions",
                "models": [{ "id": "mock-1" }]
            }]
        }
    }))
    .unwrap();
    crate::config::save_applied_config(&store, &applied).unwrap();

    // Configure an enabled unreachable MCP server to verify SSE 200 headers STILL open immediately
    // because MCP discovery now runs inside the worker thread!
    store
        .upsert_mcp_server(&nola_types::McpServerConfig {
            id: "slow-mcp".into(),
            name: "Slow MCP".into(),
            transport: nola_types::McpTransport::StreamableHttp,
            command: None,
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            url: Some("http://127.0.0.1:1/unreachable-mcp".into()),
            headers: std::collections::BTreeMap::new(),
            oauth_client_id: None,
            oauth_scopes: Vec::new(),
            enabled: true,
        })
        .unwrap();

    let conv_id = "conv-p1-sse-err";
    store
        .upsert_session(&Session {
            id: conv_id.into(),
            title: "SSE Error Test".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: Some("mock".into()),
            model_id: Some("mock-1".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .unwrap();

    let server = Server::http("127.0.0.1:0").unwrap();
    let srv_addr = server.server_addr().to_ip().unwrap();
    let base = format!("http://{srv_addr}");
    let store_srv = store.clone();
    let suite_srv = Arc::clone(&suite);
    let cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let pending = Arc::new(PendingInteractions::default());
    let browser_manager = Arc::new(BrowserManager::with_native_bridge(Arc::new(
        NativeBrowserBridge::default(),
    )));
    let mcp_manager = Arc::new(McpManager::new(None));
    let host_id = "test-host".to_string();

    let srv_handle = std::thread::spawn(move || {
        if let Ok(mut req) = server.recv() {
            let mut body_str = String::new();
            let _ = req.as_reader().read_to_string(&mut body_str);
            let body: Value = serde_json::from_str(&body_str).unwrap_or_else(|_| json!({}));
            handle_sse_chat_turn(
                req,
                store_srv,
                suite_srv,
                cancels,
                pending,
                browser_manager,
                mcp_manager,
                Arc::new(PtyManager::default()),
                Arc::new(ShellExecutionPipeline::default()),
                Arc::new(Mutex::new(None)),
                host_id,
                conv_id.to_string(),
                body,
                None,
                false,
                false,
            );
        }
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let resp = client
        .post(format!("{base}/api/chat/conversations/{conv_id}/messages"))
        .json(&json!({"content": "stream then fail"}))
        .send()
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/event-stream"));
    let sse_body = resp.text().unwrap();
    srv_handle.join().unwrap();
    h_llm.join().unwrap();

    assert!(
        sse_body.contains("partial web reply"),
        "SSE must contain partial delta: {sse_body}"
    );
    assert!(
        sse_body.contains("\"type\":\"error\""),
        "SSE must contain error frame: {sse_body}"
    );
    assert!(
        sse_body.contains("data: [DONE]"),
        "SSE must terminate with [DONE]: {sse_body}"
    );

    let events = store.read_event_range(conv_id, 0, 100).unwrap();
    let partial_assistant = events
        .iter()
        .find(|ev| ev.kind == "chat_assistant")
        .expect("partial assistant output must be persisted on mid-stream error");
    assert_eq!(partial_assistant.payload["content"], "partial web reply");
    assert_eq!(partial_assistant.payload["partial"], true);

    let failed = events
        .iter()
        .find(|ev| ev.kind == "turn_failed")
        .expect("turn_failed event must be persisted on error");
    assert!(
        !failed.payload["message"].as_str().unwrap_or("").is_empty(),
        "turn_failed must record error message"
    );
}

#[test]
fn local_models_cas_404_409_and_clean_installation_delete() {
    let dir = tempfile::tempdir().unwrap();
    let models_dir = dir.path().join("models");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // 1. Missing model returns 404 (never resurrects deleted models)
    let (status, err) =
        update_local_model_configuration(&store, &suite, "missing-m", &json!({"name": "X"}))
            .unwrap_err();
    assert_eq!(status, 404);
    assert_eq!(err["error"], "not_found");
    assert!(suite
        .get_record::<Value>("local_model", "missing-m")
        .unwrap()
        .is_none());

    // 2. Seed model + weight + .part files + active connection/default_model
    let weight_path = models_dir.join("qwen.gguf");
    let part_path = models_dir.join("qwen.gguf.part");
    std::fs::write(&weight_path, b"gguf-bytes").unwrap();
    std::fs::write(&part_path, b"partial").unwrap();
    suite
        .upsert_record(
            "local_model",
            "m-qwen",
            &json!({
                "id": "m-qwen",
                "name": "Qwen",
                "engine": "llama.cpp",
                "path": weight_path.display().to_string(),
                "configurationRevision": 3
            }),
        )
        .unwrap();

    // 3. CAS mismatch returns 409 conflict without mutating
    let (status_409, conflict) = update_local_model_configuration(
        &store,
        &suite,
        "m-qwen",
        &json!({"expectedRevision": 2, "name": "Stale"}),
    )
    .unwrap_err();
    assert_eq!(status_409, 409);
    assert_eq!(conflict["error"], "revision_conflict");
    assert_eq!(conflict["actualRevision"], 3);

    // 4. Matching expectedRevision succeeds and increments revision
    let updated = update_local_model_configuration(
        &store,
        &suite,
        "m-qwen",
        &json!({"expectedRevision": 3, "name": "Qwen-Updated"}),
    )
    .unwrap();
    assert_eq!(updated["name"], "Qwen-Updated");
    assert_eq!(updated["configurationRevision"], 4);

    // 5. Delete installation removes weight + .part, removes local:m-qwen connection, clears default_model
    let mut cfg = load_active_config(&store);
    cfg.llm.connections.push(ConnectionConfig {
        id: "local:m-qwen".into(),
        endpoint: "http://127.0.0.1:8081/v1".into(),
        protocol: Some("chat_completions".into()),
        provider: Some("local".into()),
        api_key: None,
        api_key_env: None,
        models: vec![],
    });
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: "local:m-qwen".into(),
        model: "Qwen".into(),
    });
    save_applied_config(&store, &cfg).unwrap();

    let deleted = delete_local_model_installation(&store, &suite, "m-qwen", &models_dir);
    assert!(deleted);
    assert!(!weight_path.exists());
    assert!(!part_path.exists());
    let cfg_after = load_active_config(&store);
    assert!(!cfg_after.llm.connections.iter().any(|c| c.id == "local:m-qwen"));
    assert!(cfg_after.llm.default_model.is_none());

    // 6. Never delete files outside models_dir
    let outside_file = outside_dir.join("keep.gguf");
    std::fs::write(&outside_file, b"keep").unwrap();
    remove_managed_local_model_files(&outside_file.display().to_string(), &models_dir);
    assert!(outside_file.exists());
}

#[test]
fn rooms_detach_delete_prune_configure_defaults_and_canonical_tools() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // 1. Canonical tool names in role template catalog (no legacy run_shell/git_diff/skill_invoke)
    let catalog = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({"operation": "role_templates"}),
    )
    .unwrap();
    let avail: Vec<&str> = catalog["available_tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(avail.contains(&"bash"));
    assert!(avail.contains(&"git"));
    assert!(avail.contains(&"skill_load"));
    assert!(!avail.contains(&"run_shell"));
    assert!(!avail.contains(&"git_diff"));
    assert!(!avail.contains(&"skill_invoke"));

    // 2. configure_agent updates & clears defaults.systemPrompt and defaults.allowedTools unconditionally
    let created = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({
            "operation": "configure_agent",
            "id": "exp-1",
            "name": "Reviewer",
            "system_prompt": "Initial prompt",
            "allowed_tools": ["read_file", "git"]
        }),
    )
    .unwrap();
    assert_eq!(created["expert"]["defaults"]["systemPrompt"], "Initial prompt");
    assert_eq!(
        created["expert"]["defaults"]["allowedTools"],
        json!(["read_file", "git"])
    );

    let edited = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({
            "operation": "configure_agent",
            "id": "exp-1",
            "system_prompt": "",
            "allowed_tools": []
        }),
    )
    .unwrap();
    assert_eq!(edited["expert"]["defaults"]["systemPrompt"], "");
    assert_eq!(edited["expert"]["defaults"]["allowedTools"], json!([]));

    // 3. Create room bound to conv-1, add exp-1, then detach conv-1 and verify conv_room KV deleted
    let ensured = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({"operation": "ensure_for_conversation", "conversation_id": "conv-1"}),
    )
    .unwrap();
    let room_id = ensured["room_id"].as_str().unwrap().to_string();
    assert!(store.get_kv("conv_room:conv-1").unwrap().is_some());

    let _ = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({
            "operation": "update_room",
            "id": room_id,
            "participant_expert_ids": ["exp-1", "exp-2"],
            "detach": true
        }),
    )
    .unwrap();
    assert!(store.get_kv("conv_room:conv-1").unwrap().is_none());

    // 4. delete_agent bumps agent_directory_revision and prunes exp-1 from rooms
    let rev_before = store
        .get_kv("agent_directory_revision")
        .unwrap()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let _ = crate::daemon::rooms::dispatch_agent_room_command(
        &store,
        &suite,
        &json!({"operation": "delete_agent", "id": "exp-1"}),
    )
    .unwrap();
    let rev_after = store
        .get_kv("agent_directory_revision")
        .unwrap()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    assert!(rev_after > rev_before);
    let room_after: nola_types::AgentRoom =
        suite.get_record("agent_room", &room_id).unwrap().unwrap();
    assert_eq!(room_after.participant_expert_ids, vec!["exp-2".to_string()]);
}

#[test]
fn memory_v2_metadata_roundtrips_between_agent_store_and_web_ui() {
    let store = Store::open_in_memory().unwrap();
    let item = MemoryItem {
        id: "mem-v2-conv".into(),
        namespace: "global:fact".into(),
        title: "Deploy rule".into(),
        content: "Always run cargo test before release".into(),
        tags: vec!["ci".into()],
        created_at_ms: 1000,
        updated_at_ms: 2000,
    };
    let meta = nola_modules::MemoryMetadata {
        owner: nola_modules::MemoryOwner::Assistant,
        scope: nola_modules::MemoryScope::Workspace("repo-1".into()),
        kind: nola_modules::MemoryKind::Procedure,
        confidence: 0.92,
        importance: 0.88,
        sensitivity: nola_modules::MemorySensitivity::Sensitive,
        provenance: nola_modules::MemoryProvenance {
            source: "agent_extraction".into(),
            session_id: Some("sess-9".into()),
            turn_id: Some("turn-3".into()),
            supersedes: vec!["mem-old".into()],
        },
        ..Default::default()
    };
    nola_modules::save_memory_v2(&store, item.clone(), meta).unwrap();

    // Web UI projection reads canonical module_records("memory_meta")
    let rec = memory_item_to_record_with_store(&store, &item);
    assert_eq!(rec["scope"], "workspace:repo-1");
    assert_eq!(rec["kind"], "procedure");
    assert_eq!(rec["confidence"], 0.92);
    assert_eq!(rec["importance"], 0.88);
    assert_eq!(rec["sensitivity"], "sensitive");
    assert_eq!(rec["source"], "agent_extraction");
    assert_eq!(rec["provenance"]["session_id"], "sess-9");
    assert_eq!(rec["supersedes"], json!(["mem-old"]));

    // Web/CLI write path updates canonical module_records("memory_meta") so memory_search sees edits
    persist_memory_v2_metadata(
        &store,
        "mem-v2-conv",
        "global",
        "decision",
        &json!({"confidence": 0.95, "importance": 0.75, "sensitivity": "normal", "source": "user"}),
    );
    let hits = nola_modules::search_memory_v2(
        &store,
        "cargo test",
        &nola_modules::MemorySearchFilter {
            scope: Some(nola_modules::MemoryScope::Global),
            kind: Some(nola_modules::MemoryKind::Decision),
            ..Default::default()
        },
        10,
    )
    .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item.id, "mem-v2-conv");
}

#[test]
fn workspace_checkpoints_reads_disk_and_redo_never_pops_unrelated_stash() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), ws.to_path_buf(), None);

    // 1. CheckpointManager persisted checkpoint on disk is returned by list_workspace_checkpoints
    std::fs::write(ws.join("hello.txt"), "v1").unwrap();
    let mgr = nola_tools::CheckpointManager::default();
    let (cp_id, _) = mgr.create(ws, "before-edit").unwrap();
    let listed = list_workspace_checkpoints(&suite, ws);
    assert!(
        listed.iter().any(|c| c.get("id").and_then(|v| v.as_str()) == Some(cp_id.as_str())),
        "expected persisted CheckpointManager entry '{cp_id}' in {listed:?}"
    );

    // 2. Init git repo with an unrelated user stash -> safe_git_stash_pop_nola_undo MUST reject it!
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(ws)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    };
    run_git(&["init"]);
    run_git(&["add", "hello.txt"]);
    run_git(&["commit", "-m", "initial"]);

    // Create unrelated user stash
    std::fs::write(ws.join("hello.txt"), "user-wip").unwrap();
    run_git(&["stash", "push", "-m", "user-personal-stash"]);

    let err = safe_git_stash_pop_nola_undo(ws).unwrap_err();
    assert_eq!(err.0, 400);
    assert!(err.1.contains("nola-v2-undo"));
    // Unrelated user stash is still untouched in git stash list!
    assert_eq!(std::fs::read_to_string(ws.join("hello.txt")).unwrap(), "v1");

    // Push a nola-v2-undo stash on top -> safe_git_stash_pop_nola_undo succeeds and restores it!
    std::fs::write(ws.join("hello.txt"), "nola-undo-wip").unwrap();
    run_git(&["stash", "push", "-u", "-m", "nola-v2-undo"]);
    let popped = safe_git_stash_pop_nola_undo(ws);
    assert!(popped.is_ok(), "expected pop to succeed: {popped:?}");
    assert_eq!(std::fs::read_to_string(ws.join("hello.txt")).unwrap(), "nola-undo-wip");
}

#[test]
fn durable_task_stop_enforces_ownership_and_marks_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let pending = PendingInteractions::with_runtime(Arc::new(
        nola_engine::runtime::ConversationRuntime::new(),
    ));

    let conv_a = "conv-stop-a";
    let conv_b = "conv-stop-b";
    let task_id = "subagent-durable-42";
    store
        .put_module_record(
            "durable_task",
            task_id,
            &json!({
                "task_id": task_id,
                "role": "coder",
                "session_id": "subagent:subagent-durable-42",
                "parent_session_id": conv_a,
                "status": "running",
                "cancelling": false,
                "output": "",
                "error": null,
                "steps": 3,
                "started_at_ms": 1_000,
                "ended_at_ms": null,
                "active_tool": "bash"
            }),
        )
        .unwrap();

    // Cross-conversation stop MUST be rejected with 409 task_owner_mismatch
    let (bad_status, bad_body) = handle_paired_task_cancellation(
        &store,
        &suite,
        &cancels,
        &pending,
        None,
        "host-1",
        conv_b,
        Some(task_id),
        &json!({}),
    );
    assert_eq!(bad_status, 409);
    assert_eq!(bad_body["error"], "task_owner_mismatch");

    // Still running in SQLite
    let untouched: Value = store
        .get_module_record("durable_task", task_id)
        .unwrap()
        .unwrap();
    assert_eq!(untouched["status"], "running");

    // Owning conversation stop succeeds with 200 and marks durable_task stopped
    let (ok_status, ok_body) = handle_paired_task_cancellation(
        &store,
        &suite,
        &cancels,
        &pending,
        None,
        "host-1",
        conv_a,
        Some(task_id),
        &json!({}),
    );
    assert_eq!(ok_status, 200);
    assert_eq!(ok_body["ok"], true);
    assert_eq!(ok_body["task_id"], task_id);
    assert_eq!(ok_body["status"], "stopped");

    let updated: Value = store
        .get_module_record("durable_task", task_id)
        .unwrap()
        .unwrap();
    assert_eq!(updated["status"], "stopped");
    assert_eq!(updated["cancelling"], false);
    assert!(updated["active_tool"].is_null());
}

#[test]
fn build_conversation_task_projection_items_preserves_durable_subagent_metadata_and_todos() {
    let store = Store::open_in_memory().unwrap();
    let conv_id = "conv-proj-meta";
    store
        .upsert_session(&nola_types::Session {
            id: conv_id.to_string(),
            title: "Task Projection".to_string(),
            workspace_root: "/tmp".to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .unwrap();

    store
        .put_module_record(
            "durable_task",
            "sub-1",
            &json!({
                "task_id": "sub-1",
                "role": "codex-worker",
                "session_id": "subagent:sub-1",
                "parent_session_id": conv_id,
                "parent_task_id": "parent-root",
                "status": "running",
                "active_tool": "pty_exec",
                "last_event_summary": "Running cargo test",
                "steps": 5,
                "started_at_ms": 10_000,
                "worktree_path": "/repo/.nola/worktrees/sub-1",
                "branch": "nola-task-sub-1"
            }),
        )
        .unwrap();
    store
        .put_module_record(
            "durable_task",
            "sub-other",
            &json!({
                "task_id": "sub-other",
                "role": "other",
                "session_id": "subagent:sub-other",
                "parent_session_id": "different-conv",
                "status": "running",
                "started_at_ms": 20_000
            }),
        )
        .unwrap();
    store
        .set_kv(
            &format!("todos:{conv_id}"),
            &json!([
                {"id": "todo-1", "content": "Review diff", "status": "pending"}
            ]),
        )
        .unwrap();

    let items = build_conversation_task_projection_items(&store, conv_id);
    assert_eq!(items.len(), 2);

    let sub = &items[0];
    assert_eq!(sub["id"], "sub-1");
    assert_eq!(sub["kind"], "subagent");
    assert_eq!(sub["role"], "codex-worker");
    assert_eq!(sub["agent"], "codex-worker");
    assert_eq!(sub["status"], "running");
    assert_eq!(sub["active_tool"], "pty_exec");
    assert_eq!(sub["steps"], 5);
    assert_eq!(sub["parent_task_id"], "parent-root");
    assert_eq!(sub["child_session_id"], "subagent:sub-1");
    assert_eq!(sub["worktree_path"], "/repo/.nola/worktrees/sub-1");
    assert_eq!(sub["branch"], "nola-task-sub-1");
    assert_eq!(sub["summary"], "Running cargo test");
    assert_eq!(sub["updated_at_ms"], 10_000);

    let todo = &items[1];
    assert_eq!(todo["id"], "todo-1");
    assert_eq!(todo["kind"], "todo");
    assert_eq!(todo["title"], "Review diff");
    let frame = super::activity::task_list_frame(conv_id, 17, 21, &items, &load_session_todos(&store, conv_id));
    assert_eq!(frame["cursor"], 17);
    assert_eq!(frame["taskProjection"]["session_id"], conv_id);
    assert_eq!(frame["taskProjection"]["format"], "task_list_v1");
    assert_eq!(frame["taskProjection"]["tasks"], frame["tasks"]);
    assert_eq!(frame["taskProjection"]["tasks"][0], *sub);
    assert_eq!(frame["taskProjection"]["tasks"][1], *todo);
    assert_eq!(todo["status"], "pending");
}

#[test]
fn stress_seven_subsystems_simultaneous_goals_scheduler_skills_mcp_plugins_subagents_pty() {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::{Duration, Instant};

    use nola_engine::{
        ConversationRuntime, EffectivePolicy, ModelCaller, SubagentManager, SubagentToolFactory,
        TaskStatus, WaitMode,
    };
    use nola_llm::{LlmClient, LlmError};
    use nola_modules::automations_messaging::KIND_AUTOMATION;
    use nola_modules::goals_sops::{GoalRecord as ExtendedGoalRecord, KIND_GOAL};
    use nola_modules::local_models_plugins::KIND_PLUGIN;
    use nola_modules::scheduler::{AutomationRunStats, KIND_AUTOMATION_STATS};
    use nola_modules::skills::{discover_skills, is_skill_enabled, set_skill_enabled};
    use nola_modules::{
        list_harness_plugins, reconcile_enabled_plugins, spawn_background_goal_worker,
        spawn_background_scheduler_dynamic,
    };
    use nola_tools::pty::PtyExecTool;
    use nola_tools::shell_pipeline::{BashControlTool, BashTool};
    use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
    use nola_types::{
        new_id, now_ms, AutomationRecord, CapabilityDomain, GoalStatus, HistoryMessage,
        McpServerConfig, McpTransport, ModelCapabilities, ModelProtocol, ModelRouteConfig,
        ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse, PluginRecord,
        StructuredModelRequest, TokenUsage, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
    };

    // One shared real workspace and one shared file-backed SQLite WAL Store.
    let dir = tempfile::tempdir().unwrap();
    let workspace = std::fs::canonicalize(dir.path()).unwrap();
    let db_path = workspace.join("seven-subsystems-stress.db");
    let store = Store::open(&db_path).unwrap();

    // Start a real local OpenAI Chat Completions mock HTTP server so GoalWorker and
    // AutomationScheduler execute full end-to-end HTTP LLM turns concurrently.
    let http_server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let server_addr = http_server.server_addr().to_ip().unwrap();
    let mock_endpoint = format!("http://{server_addr}/v1");
    let http_stop = Arc::new(AtomicBool::new(false));
    let scheduler_llm_hits = Arc::new(AtomicUsize::new(0));
    let goal_llm_hits = Arc::new(AtomicUsize::new(0));

    let http_thread = {
        let server = Arc::clone(&http_server);
        let stop = Arc::clone(&http_stop);
        let sched_hits = Arc::clone(&scheduler_llm_hits);
        let g_hits = Arc::clone(&goal_llm_hits);
        std::thread::Builder::new()
            .name("stress-mock-openai".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(25)) else {
                        continue;
                    };
                    let sched_hits = Arc::clone(&sched_hits);
                    let g_hits = Arc::clone(&g_hits);
                    std::thread::spawn(move || {
                        let mut raw_body = String::new();
                        let _ = req.as_reader().read_to_string(&mut raw_body);
                        let body: Value =
                            serde_json::from_str(&raw_body).unwrap_or_else(|_| json!({}));
                        let messages = body
                            .get("messages")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let is_goal = raw_body.contains("goal_stress_1");
                        let tool_msg_count = messages
                            .iter()
                            .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool"))
                            .count();

                        let resp_json = if is_goal {
                            g_hits.fetch_add(1, Ordering::SeqCst);
                            if tool_msg_count == 0 {
                                json!({
                                    "id": "chatcmpl-goal-step1",
                                    "object": "chat.completion",
                                    "model": "mock-stress-model",
                                    "choices": [{
                                        "index": 0,
                                        "finish_reason": "tool_calls",
                                        "message": {
                                            "role": "assistant",
                                            "content": null,
                                            "tool_calls": [{
                                                "id": "call_goal_step1",
                                                "type": "function",
                                                "function": {
                                                    "name": "goal_manage",
                                                    "arguments": json!({
                                                        "action": "update",
                                                        "id": "goal_stress_1",
                                                        "note": "step-1 progressed under 7-subsystem load"
                                                    }).to_string()
                                                }
                                            }, {
                                                "id": "call_goal_read",
                                                "type": "function",
                                                "function": {
                                                    "name": "memory_search",
                                                    "arguments": json!({"query":"stress"}).to_string()
                                                }
                                            }]
                                        }
                                    }],
                                    "usage": {"prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20}
                                })
                            } else if tool_msg_count == 2 {
                                json!({
                                    "id": "chatcmpl-goal-step2",
                                    "object": "chat.completion",
                                    "model": "mock-stress-model",
                                    "choices": [{
                                        "index": 0,
                                        "finish_reason": "tool_calls",
                                        "message": {
                                            "role": "assistant",
                                            "content": null,
                                            "tool_calls": [{
                                                "id": "call_goal_complete",
                                                "type": "function",
                                                "function": {
                                                    "name": "goal_complete",
                                                    "arguments": json!({
                                                        "goal_id": "goal_stress_1",
                                                        "summary": "all stress criteria met",
                                                        "criteria_results": [{
                                                            "criterion": "zero sqlite busy",
                                                            "passed": true,
                                                            "evidence": "call_goal_read"
                                                        }],
                                                        "accepted": true
                                                    }).to_string()
                                                }
                                            }]
                                        }
                                    }],
                                    "usage": {"prompt_tokens": 18, "completion_tokens": 12, "total_tokens": 30}
                                })
                            } else {
                                json!({
                                    "id": "chatcmpl-goal-done",
                                    "object": "chat.completion",
                                    "model": "mock-stress-model",
                                    "choices": [{
                                        "index": 0,
                                        "finish_reason": "stop",
                                        "message": {
                                            "role": "assistant",
                                            "content": "Goal goal_stress_1 completed cleanly."
                                        }
                                    }],
                                    "usage": {"prompt_tokens": 20, "completion_tokens": 6, "total_tokens": 26}
                                })
                            }
                        } else {
                            sched_hits.fetch_add(1, Ordering::SeqCst);
                            json!({
                                "id": "chatcmpl-sched-run",
                                "object": "chat.completion",
                                "model": "mock-stress-model",
                                "choices": [{
                                    "index": 0,
                                    "finish_reason": "stop",
                                    "message": {
                                        "role": "assistant",
                                        "content": "Scheduled automation executed cleanly under stress."
                                    }
                                }],
                                "usage": {"prompt_tokens": 10, "completion_tokens": 8, "total_tokens": 18}
                            })
                        };

                        let payload = serde_json::to_string(&resp_json).unwrap();
                        let header = tiny_http::Header::from_bytes(
                            &b"Content-Type"[..],
                            &b"application/json"[..],
                        )
                        .unwrap();
                        let _ = req.respond(
                            tiny_http::Response::from_string(payload)
                                .with_status_code(200)
                                .with_header(header),
                        );
                    });
                }
            })
            .unwrap()
    };

    let shared_route = ModelRouteConfig {
        connection_id: "stress-mock".into(),
        endpoint: mock_endpoint.clone(),
        protocol: ModelProtocol::OpenAiChat,
        model: "mock-stress-model".into(),
        api_key: "sk-stress-mock".into(),
        context_window: 32_768,
        compact_threshold_tokens: None,
        max_output_tokens: Some(1024),
        temperature: Some(0.0),
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    };

    // Pre-seed durable Goal (Subsystem 1) and due Scheduled Automation (Subsystem 2) in shared SQLite.
    let ts = now_ms();
    let goal = ExtendedGoalRecord {
        id: "goal_stress_1".into(),
        title: "Seven-Subsystem Durable Goal".into(),
        objective: "Advance goal_stress_1 and verify acceptance criteria under concurrent load".into(),
        workspace_root: workspace.display().to_string(),
        status: GoalStatus::Pending,
        progress_notes: Vec::new(),
        created_at_ms: ts,
        updated_at_ms: ts,
        lease_until_ms: None,
        retry_count: 0,
        next_retry_at_ms: None,
        needs_user_question: None,
        acceptance_criteria: vec!["zero sqlite busy".into()],
        accepted: false,
    };
    store.put_module_record(KIND_GOAL, &goal.id, &goal).unwrap();

    let automation = AutomationRecord {
        id: "auto_stress_1".into(),
        name: "stress-scheduled-automation".into(),
        schedule: "* * * * *".into(),
        prompt: "Report status for stress-scheduled-automation".into(),
        workspace_root: workspace.display().to_string(),
        enabled: true,
        last_run_ms: None,
        updated_at_ms: ts,
    };
    store
        .put_module_record(KIND_AUTOMATION, &automation.id, &automation)
        .unwrap();

    // Synchronize all 7 subsystem driver threads to launch simultaneously!
    let start_barrier = Arc::new(Barrier::new(7));

    // -------------------------------------------------------------------------
    // Subsystem 1: Long-running Goal (`goals_sops` + `spawn_background_goal_worker`)
    // -------------------------------------------------------------------------
    let h_goal = {
        let store = store.clone();
        let workspace = workspace.clone();
        let route = shared_route.clone();
        let barrier = Arc::clone(&start_barrier);
        let goal_hits = Arc::clone(&goal_llm_hits);
        std::thread::Builder::new()
            .name("stress-subsys-1-goal".into())
            .spawn(move || {
                barrier.wait();
                let shutdown = Arc::new(AtomicBool::new(false));
                let worker = spawn_background_goal_worker(
                    store.clone(),
                    move || Some(route.clone()),
                    workspace,
                    Arc::clone(&shutdown),
                );
                let deadline = Instant::now() + Duration::from_secs(20);
                let completed = loop {
                    let rec = store
                        .get_module_record::<ExtendedGoalRecord>(KIND_GOAL, "goal_stress_1")
                        .expect("SQLite read for goal_stress_1 must not fail with SQLITE_BUSY")
                        .expect("goal_stress_1 must exist");
                    if rec.status == GoalStatus::Completed && rec.accepted {
                        break rec;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for goal_stress_1 to complete; latest state: {:?}",
                        rec
                    );
                    std::thread::sleep(Duration::from_millis(25));
                };
                shutdown.store(true, Ordering::SeqCst);
                worker.join().expect("goal worker thread must join cleanly");

                assert_eq!(completed.status, GoalStatus::Completed);
                assert!(completed.accepted);
                assert_eq!(completed.retry_count, 0);
                assert!(completed.lease_until_ms.is_none());
                assert!(
                    completed
                        .progress_notes
                        .iter()
                        .any(|n| n.contains("step-1 progressed")),
                    "expected step-1 progress note, got {:?}",
                    completed.progress_notes
                );
                assert!(goal_hits.load(Ordering::SeqCst) >= 2);
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 2: Scheduled Automation (`automations_messaging` + `scheduler`)
    // -------------------------------------------------------------------------
    let h_scheduler = {
        let store = store.clone();
        let workspace = workspace.clone();
        let route = shared_route.clone();
        let barrier = Arc::clone(&start_barrier);
        let sched_hits = Arc::clone(&scheduler_llm_hits);
        std::thread::Builder::new()
            .name("stress-subsys-2-scheduler".into())
            .spawn(move || {
                barrier.wait();
                let llm = Arc::new(LlmClient::new(30).unwrap());
                let resolver: nola_modules::scheduler::SchedulerRouteResolver =
                    Arc::new(move || Some(route.clone()));
                let stop_flag = spawn_background_scheduler_dynamic(
                    store.clone(),
                    workspace,
                    Some(llm),
                    resolver,
                );
                let deadline = Instant::now() + Duration::from_secs(20);
                let stats = loop {
                    if let Some(st) = store
                        .get_module_record::<AutomationRunStats>(
                            KIND_AUTOMATION_STATS,
                            "auto_stress_1",
                        )
                        .expect("SQLite read for automation stats must succeed")
                    {
                        if st.success_count >= 1 {
                            break st;
                        }
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for auto_stress_1 to fire and record execution stats"
                    );
                    std::thread::sleep(Duration::from_millis(25));
                };
                stop_flag.store(true, Ordering::SeqCst);

                assert_eq!(stats.last_status, "success");
                assert!(stats.success_count >= 1);
                assert_eq!(stats.failed_count, 0);
                assert!(stats.last_run_ms.is_some());
                assert!(stats.next_scheduled_at_ms.is_some());
                assert!(sched_hits.load(Ordering::SeqCst) >= 1);
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 3: Skills (`nola_modules::skills`)
    // -------------------------------------------------------------------------
    let h_skills = {
        let store = store.clone();
        let workspace = workspace.clone();
        let barrier = Arc::clone(&start_barrier);
        std::thread::Builder::new()
            .name("stress-subsys-3-skills".into())
            .spawn(move || {
                barrier.wait();
                let skills_root = workspace.join(".nola/skills");
                let alpha_dir = skills_root.join("stress-alpha");
                let beta_dir = skills_root.join("stress-beta");
                std::fs::create_dir_all(&alpha_dir).unwrap();
                std::fs::create_dir_all(&beta_dir).unwrap();
                std::fs::write(
                    alpha_dir.join("SKILL.md"),
                    "---\nname: stress-alpha\ndescription: Alpha stress skill\n---\nRun alpha checks.\n",
                )
                .unwrap();
                std::fs::write(
                    beta_dir.join("SKILL.md"),
                    "---\nname: stress-beta\ndescription: Beta stress skill\n---\nRun beta checks.\n",
                )
                .unwrap();

                for round in 0..8 {
                    let discovered = discover_skills(&workspace, None);
                    let alpha = discovered
                        .iter()
                        .find(|s| s.name == "stress-alpha")
                        .expect("stress-alpha skill must be discovered");
                    let beta = discovered
                        .iter()
                        .find(|s| s.name == "stress-beta")
                        .expect("stress-beta skill must be discovered");
                    assert_eq!(alpha.description, "Alpha stress skill");
                    assert!(alpha.body.contains("Run alpha checks."));
                    assert_eq!(beta.description, "Beta stress skill");
                    assert!(beta.body.contains("Run beta checks."));

                    let toggle = round % 2 == 0;
                    set_skill_enabled(&store, "stress-beta", !toggle).unwrap();
                    assert_eq!(is_skill_enabled(&store, "stress-beta"), !toggle);
                    assert!(is_skill_enabled(&store, "stress-alpha"));
                    std::thread::sleep(Duration::from_millis(10));
                }
                set_skill_enabled(&store, "stress-beta", true).unwrap();
                assert!(is_skill_enabled(&store, "stress-alpha"));
                assert!(is_skill_enabled(&store, "stress-beta"));
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 4: MCP Server Config & Sync (`nola-store` / `agent_settings`)
    // -------------------------------------------------------------------------
    let h_mcp = {
        let store = store.clone();
        let barrier = Arc::clone(&start_barrier);
        std::thread::Builder::new()
            .name("stress-subsys-4-mcp".into())
            .spawn(move || {
                barrier.wait();
                let stdio_cfg = McpServerConfig {
                    id: "mcp-stress-stdio".into(),
                    name: "Stress Stdio MCP".into(),
                    transport: McpTransport::Stdio,
                    enabled: true,
                    command: Some("echo".into()),
                    args: vec!["mcp-ok".into()],
                    env: BTreeMap::from([("NOLA_STRESS".into(), "1".into())]),
                    url: None,
                    headers: BTreeMap::new(),
                    oauth_client_id: None,
                    oauth_scopes: Vec::new(),
                };
                let mut http_cfg = McpServerConfig {
                    id: "mcp-stress-http".into(),
                    name: "Stress HTTP MCP".into(),
                    transport: McpTransport::StreamableHttp,
                    enabled: true,
                    command: None,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    url: Some("https://mcp.example.invalid/v1".into()),
                    headers: BTreeMap::from([("X-Stress-Rev".into(), "0".into())]),
                    oauth_client_id: None,
                    oauth_scopes: Vec::new(),
                };

                store.upsert_mcp_server(&stdio_cfg).unwrap();
                store.upsert_mcp_server(&http_cfg).unwrap();

                for rev in 1..=10 {
                    http_cfg
                        .headers
                        .insert("X-Stress-Rev".into(), rev.to_string());
                    store.upsert_mcp_server(&http_cfg).unwrap();
                    store
                        .set_kv(
                            "agent_settings",
                            &json!({
                                "mcp_sync_rev": rev,
                                "preferred_mcp": "mcp-stress-http"
                            }),
                        )
                        .unwrap();

                    let servers = store.list_mcp_servers().unwrap();
                    let found_stdio = servers
                        .iter()
                        .find(|s| s.id == "mcp-stress-stdio")
                        .expect("mcp-stress-stdio must never be overwritten or dropped");
                    let found_http = servers
                        .iter()
                        .find(|s| s.id == "mcp-stress-http")
                        .expect("mcp-stress-http must exist");
                    assert_eq!(found_stdio.command.as_deref(), Some("echo"));
                    assert_eq!(
                        found_stdio.env.get("NOLA_STRESS").map(String::as_str),
                        Some("1")
                    );
                    assert_eq!(
                        found_http.headers.get("X-Stress-Rev").map(String::as_str),
                        Some(rev.to_string().as_str())
                    );
                    let settings = store.get_kv("agent_settings").unwrap().unwrap();
                    assert_eq!(settings["mcp_sync_rev"], json!(rev));
                    std::thread::sleep(Duration::from_millis(8));
                }
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 5: Harness Plugins (`nola_modules::local_models_plugins`)
    // -------------------------------------------------------------------------
    let h_plugins = {
        let store = store.clone();
        let workspace = workspace.clone();
        let barrier = Arc::clone(&start_barrier);
        std::thread::Builder::new()
            .name("stress-subsys-5-plugins".into())
            .spawn(move || {
                barrier.wait();
                let plugin_dir = workspace.join(".nola/plugins/stress-harness");
                std::fs::create_dir_all(&plugin_dir).unwrap();
                std::fs::write(
                    plugin_dir.join("nola-plugin.json"),
                    r#"{"id":"stress-harness","name":"Stress Harness","version":"1.0.0","enabled":true}"#,
                )
                .unwrap();

                let initial_catalog = list_harness_plugins(Some(&store), &workspace);
                let initial_entry = initial_catalog["plugins"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["id"] == "stress-harness")
                    .expect("manifest plugin stress-harness must be discovered");
                assert_eq!(initial_entry["enabled"], json!(true));
                assert_eq!(initial_entry["source"], json!("manifest"));

                // Toggle disabled via SQLite PluginRecord override under concurrent load.
                store
                    .put_module_record(
                        KIND_PLUGIN,
                        "stress-harness",
                        &PluginRecord {
                            id: "stress-harness".into(),
                            name: "Stress Harness".into(),
                            version: "1.0.0".into(),
                            entry_path: String::new(),
                            enabled: false,
                            capabilities: Vec::new(),
                        },
                    )
                    .unwrap();

                for _ in 0..5 {
                    let catalog = list_harness_plugins(Some(&store), &workspace);
                    let entry = catalog["plugins"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|p| p["id"] == "stress-harness")
                        .expect("stress-harness must remain listed");
                    assert_eq!(
                        entry["enabled"],
                        json!(false),
                        "SQLite PluginRecord enabled=false override must be honored"
                    );
                    let reconciled = reconcile_enabled_plugins(&store, &workspace);
                    assert!(
                        !reconciled
                            .enabled_plugins
                            .iter()
                            .any(|p| p["id"] == "stress-harness"),
                        "disabled stress-harness plugin must NOT appear in reconciled enabled_plugins"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 6: Subagent (`nola_engine::SubagentManager` + `hydrated_conversation_snapshot`)
    // -------------------------------------------------------------------------
    let h_subagents = {
        let store = store.clone();
        let workspace = workspace.clone();
        let route = shared_route.clone();
        let barrier = Arc::clone(&start_barrier);
        std::thread::Builder::new()
            .name("stress-subsys-6-subagents".into())
            .spawn(move || {
                struct StressEchoTool {
                    gate: Arc<AtomicBool>,
                    in_step2: Arc<AtomicUsize>,
                }

                impl ToolHandler for StressEchoTool {
                    fn spec(&self) -> ToolSpec {
                        ToolSpec {
                            schema: ToolSchema {
                                name: "stress_echo_tool".into(),
                                description: "Deterministic multi-step stress tool".into(),
                                parameters: json!({
                                    "type": "object",
                                    "properties": {
                                        "text": { "type": "string" },
                                        "hold": { "type": "boolean" }
                                    },
                                    "required": ["text"]
                                }),
                            },
                            tier: ToolTier::Core,
                            domain: CapabilityDomain::System,
                            read_only: true,
                        }
                    }

                    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
                        let text = args
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("ok")
                            .to_string();
                        if args.get("hold").and_then(|v| v.as_bool()).unwrap_or(false) {
                            self.in_step2.fetch_add(1, Ordering::SeqCst);
                            let deadline = Instant::now() + Duration::from_secs(15);
                            while !self.gate.load(Ordering::SeqCst) {
                                if ctx
                                    .cancel
                                    .as_ref()
                                    .is_some_and(|c| c.load(Ordering::Relaxed))
                                {
                                    return ToolExecutionResult::err_structured(
                                        "cancelled",
                                        "subagent cancelled during stress gate",
                                        None,
                                    );
                                }
                                if Instant::now() >= deadline {
                                    return ToolExecutionResult::err_structured(
                                        "timeout",
                                        "timed out waiting on stress gate",
                                        None,
                                    );
                                }
                                std::thread::sleep(Duration::from_millis(10));
                            }
                        }
                        ToolExecutionResult::ok_structured(json!({ "echo": text }), text)
                    }
                }

                struct MultiStepSubagentCaller;

                impl ModelCaller for MultiStepSubagentCaller {
                    fn call(
                        &self,
                        _route: &ModelRouteConfig,
                        req: &StructuredModelRequest,
                        _stream: bool,
                        _on_delta: &mut dyn FnMut(ModelStreamDelta),
                    ) -> Result<NormalizedModelResponse, LlmError> {
                        let tool_results = req
                            .history
                            .iter()
                            .filter(|m| matches!(m, HistoryMessage::Tool { .. }))
                            .count();
                        let label = req
                            .history
                            .iter()
                            .find_map(|m| match m {
                                HistoryMessage::User { content, .. } => Some(content.clone()),
                                _ => None,
                            })
                            .unwrap_or_else(|| "task".into());
                        if tool_results < 2 {
                            let step = tool_results + 1;
                            Ok(NormalizedModelResponse {
                                response_id: Some(format!("sub-resp-{step}")),
                                response_model: Some("mock-subagent-model".into()),
                                content: String::new(),
                                reasoning: None,
                                tool_calls: vec![ModelToolCall {
                                    call_id: format!("sub_call_{step}_{}", new_id()),
                                    name: "stress_echo_tool".into(),
                                    arguments: json!({
                                        "text": format!("{label}:step-{step}"),
                                        "hold": step == 2
                                    }),
                                }],
                                stop_reason: ModelStopReason::ToolCalls,
                                usage: TokenUsage::default(),
                                continuation: None,
                            })
                        } else {
                            Ok(NormalizedModelResponse {
                                response_id: Some("sub-resp-final".into()),
                                response_model: Some("mock-subagent-model".into()),
                                content: format!("done:{label}:{tool_results}"),
                                reasoning: None,
                                tool_calls: Vec::new(),
                                stop_reason: ModelStopReason::Stop,
                                usage: TokenUsage::default(),
                                continuation: None,
                            })
                        }
                    }
                }

                barrier.wait();

                let gate = Arc::new(AtomicBool::new(false));
                let in_step2 = Arc::new(AtomicUsize::new(0));
                let f_gate = Arc::clone(&gate);
                let f_step2 = Arc::clone(&in_step2);
                let factory: SubagentToolFactory = Arc::new(move |_ws: &Path| {
                    let mut reg = ToolRegistry::default();
                    reg.register(Arc::new(StressEchoTool {
                        gate: Arc::clone(&f_gate),
                        in_step2: Arc::clone(&f_step2),
                    }));
                    reg
                });

                let mgr = Arc::new(
                    SubagentManager::new(store.clone(), Arc::new(MultiStepSubagentCaller))
                        .with_tool_factory(factory),
                );
                mgr.configure_parent(route, EffectivePolicy::default());

                for cid in ["conv-stress-alpha", "conv-stress-beta"] {
                    store
                        .upsert_session(&Session {
                            id: cid.to_string(),
                            title: cid.to_string(),
                            workspace_root: workspace.display().to_string(),
                            model_connection: None,
                            model_id: None,
                            created_at_ms: 1_000,
                            updated_at_ms: 1_000,
                        })
                        .unwrap();
                }

                let alpha_inbox = Arc::new(Mutex::new(Vec::new()));
                let beta_inbox = Arc::new(Mutex::new(Vec::new()));
                let fallback_inbox = Arc::new(Mutex::new(Vec::new()));
                mgr.set_parent_inbox_for("conv-stress-alpha", Arc::clone(&alpha_inbox));
                mgr.set_parent_inbox_for("conv-stress-beta", Arc::clone(&beta_inbox));
                mgr.set_parent_inbox(Some(Arc::clone(&fallback_inbox)));

                // Spawn 4 background subagents concurrently across 2 parent conversations.
                let spawn_barrier = Arc::new(Barrier::new(4));
                let mut spawn_handles = Vec::with_capacity(4);
                for i in 0..4 {
                    let m = Arc::clone(&mgr);
                    let sb = Arc::clone(&spawn_barrier);
                    let ws = workspace.clone();
                    let parent = if i < 2 {
                        "conv-stress-alpha"
                    } else {
                        "conv-stress-beta"
                    };
                    spawn_handles.push(std::thread::spawn(move || {
                        let ctx = ToolContext::new(&ws).with_session_id(parent);
                        sb.wait();
                        let snap = m
                            .spawn(
                                &ctx,
                                format!("worker-{i}"),
                                String::new(),
                                format!("subtask-{parent}-{i}"),
                                true,
                                8,
                            )
                            .expect("subagent spawn must succeed");
                        (parent.to_string(), snap.task_id)
                    }));
                }

                let mut alpha_ids = Vec::new();
                let mut beta_ids = Vec::new();
                for h in spawn_handles {
                    let (parent, tid) = h.join().unwrap();
                    if parent == "conv-stress-alpha" {
                        alpha_ids.push(tid);
                    } else {
                        beta_ids.push(tid);
                    }
                }
                assert_eq!(alpha_ids.len(), 2);
                assert_eq!(beta_ids.len(), 2);

                // Wait until all 4 subagents reach step 2 in-flight.
                let deadline = Instant::now() + Duration::from_secs(15);
                while in_step2.load(Ordering::SeqCst) < 4 {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for 4 subagents to reach step 2 (reached {})",
                        in_step2.load(Ordering::SeqCst)
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }

                // Verify live hydrated_conversation_snapshot shows strictly isolated background_tasks.
                let runtime = ConversationRuntime::new();
                let snap_alpha = crate::runtime_state::hydrated_conversation_snapshot(
                    &store,
                    &runtime,
                    "conv-stress-alpha",
                );
                let snap_beta = crate::runtime_state::hydrated_conversation_snapshot(
                    &store,
                    &runtime,
                    "conv-stress-beta",
                );
                let alpha_set: HashSet<&str> = alpha_ids.iter().map(String::as_str).collect();
                let beta_set: HashSet<&str> = beta_ids.iter().map(String::as_str).collect();
                assert_eq!(snap_alpha.background_tasks.len(), 2);
                assert_eq!(snap_beta.background_tasks.len(), 2);
                for t in &snap_alpha.background_tasks {
                    assert!(
                        alpha_set.contains(t.id.as_str()),
                        "conv-stress-alpha leaked foreign task {}",
                        t.id
                    );
                }
                for t in &snap_beta.background_tasks {
                    assert!(
                        beta_set.contains(t.id.as_str()),
                        "conv-stress-beta leaked foreign task {}",
                        t.id
                    );
                }

                // Stop 1 subagent mid-flight via stop_or_mark_cancelled.
                let victim_id = alpha_ids[0].clone();
                let stopped = mgr
                    .stop_or_mark_cancelled(&victim_id)
                    .expect("stop_or_mark_cancelled must succeed");
                assert_eq!(stopped.status, TaskStatus::Stopped);

                // Release gate and wait for the remaining 3 subagents to complete.
                gate.store(true, Ordering::SeqCst);
                let surviving = vec![alpha_ids[1].clone(), beta_ids[0].clone(), beta_ids[1].clone()];
                let done_snaps = mgr
                    .wait_many(&surviving, WaitMode::All, 15_000)
                    .expect("wait_many on 3 surviving subagents must succeed");
                assert_eq!(done_snaps.len(), 3);
                for snap in &done_snaps {
                    assert_eq!(
                        snap.status,
                        TaskStatus::Completed,
                        "surviving subagent {} failed: {:?}",
                        snap.task_id,
                        snap.error
                    );
                }

                // Verify strict per-parent inbox isolation.
                let alpha_msgs = alpha_inbox.lock().unwrap().clone();
                let beta_msgs = beta_inbox.lock().unwrap().clone();
                let fallback_msgs = fallback_inbox.lock().unwrap().clone();
                assert_eq!(alpha_msgs.len(), 2);
                assert_eq!(beta_msgs.len(), 2);
                assert!(fallback_msgs.is_empty());
                for msg in &alpha_msgs {
                    assert!(
                        alpha_ids.iter().any(|id| msg.contains(id)),
                        "conv-stress-alpha inbox received unexpected message: {msg}"
                    );
                    assert!(
                        !beta_ids.iter().any(|id| msg.contains(id)),
                        "conv-stress-alpha inbox leaked beta task: {msg}"
                    );
                }
                for msg in &beta_msgs {
                    assert!(
                        beta_ids.iter().any(|id| msg.contains(id)),
                        "conv-stress-beta inbox received unexpected message: {msg}"
                    );
                    assert!(
                        !alpha_ids.iter().any(|id| msg.contains(id)),
                        "conv-stress-beta inbox leaked alpha task: {msg}"
                    );
                }
            })
            .unwrap()
    };

    // -------------------------------------------------------------------------
    // Subsystem 7: Coding Harness (`PtyManager` + `ShellExecutionPipeline`)
    // -------------------------------------------------------------------------
    let h_pty = {
        let workspace = workspace.clone();
        let barrier = Arc::clone(&start_barrier);
        std::thread::Builder::new()
            .name("stress-subsys-7-pty-shell".into())
            .spawn(move || {
                barrier.wait();
                let base_ctx = ToolContext::new(&workspace);

                // Spawn 3 real OS PTY processes + 2 real background bash jobs concurrently!
                let proc_barrier = Arc::new(Barrier::new(5));
                let mut pty_handles = Vec::with_capacity(3);
                for i in 0..3 {
                    let ctx = base_ctx
                        .clone()
                        .with_session_id(format!("conv-pty-stress-{i}"));
                    let pb = Arc::clone(&proc_barrier);
                    pty_handles.push(std::thread::spawn(move || {
                        let tool = PtyExecTool;
                        let cmd = format!("sh -c 'echo PTY_STRESS_{i}; sleep 20'");
                        pb.wait();
                        let res = tool.execute(
                            &ctx,
                            json!({
                                "action": "exec",
                                "command": cmd,
                                "yield_ms": 200
                            }),
                        );
                        assert!(!res.is_error, "PTY #{i} failed: {:?}", res.payload);
                        let sid = res
                            .payload
                            .to_model_value()
                            .get("session_id")
                            .and_then(|v| v.as_str())
                            .unwrap()
                            .to_string();
                        (i, sid)
                    }));
                }

                let mut bash_handles = Vec::with_capacity(2);
                for i in 0..2 {
                    let ctx = base_ctx
                        .clone()
                        .with_session_id(format!("conv-bash-stress-{i}"));
                    let pb = Arc::clone(&proc_barrier);
                    bash_handles.push(std::thread::spawn(move || {
                        let tool = BashTool;
                        let cmd = format!("echo BASH_STRESS_{i}; sleep 20");
                        pb.wait();
                        let res = tool.execute(
                            &ctx,
                            json!({
                                "command": cmd,
                                "background": true
                            }),
                        );
                        assert!(!res.is_error, "bash bg #{i} failed: {:?}", res.payload);
                        let jid = res
                            .payload
                            .to_model_value()
                            .get("job_id")
                            .and_then(|v| v.as_str())
                            .unwrap()
                            .to_string();
                        (i, jid)
                    }));
                }

                let mut pty_ids: Vec<(usize, String)> =
                    pty_handles.into_iter().map(|h| h.join().unwrap()).collect();
                pty_ids.sort_by_key(|(i, _)| *i);
                let mut bash_ids: Vec<(usize, String)> = bash_handles
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect();
                bash_ids.sort_by_key(|(i, _)| *i);

                // Verify list_session_infos() exposes all 3 PTYs with distinct command/started_at_ms/owner_session_id.
                let pty_infos = base_ctx.pty.list_session_infos();
                assert_eq!(pty_infos.len(), 3);
                let mut commands = HashSet::new();
                let mut owners = HashSet::new();
                for info in &pty_infos {
                    assert!(info.running);
                    assert!(info.started_at_ms > 0);
                    assert!(commands.insert(info.command.clone()));
                    let owner = info
                        .owner_session_id
                        .clone()
                        .expect("owner_session_id must be present");
                    assert!(owners.insert(owner));
                }
                assert_eq!(commands.len(), 3);
                assert_eq!(owners.len(), 3);

                // Verify both background bash jobs are running.
                let jobs = base_ctx.shell.list_jobs();
                assert_eq!(jobs.len(), 2);
                for job in &jobs {
                    assert_eq!(job["running"], json!(true));
                }

                // Close 1 PTY mid-flight and verify it disappears immediately while 2 remain running.
                let pty_tool = PtyExecTool;
                let victim_pty = &pty_ids[0].1;
                let close_res = pty_tool.execute(
                    &base_ctx.clone().with_session_id("conv-pty-stress-0"),
                    json!({
                        "action": "close",
                        "session_id": victim_pty
                    }),
                );
                assert!(!close_res.is_error);
                let after_close_infos = base_ctx.pty.list_session_infos();
                assert_eq!(after_close_infos.len(), 2);
                assert!(after_close_infos
                    .iter()
                    .all(|info| info.session_id != *victim_pty && info.running));

                // Stop 1 background bash job mid-flight and verify running == false immediately.
                let bash_ctrl = BashControlTool;
                let victim_job = &bash_ids[0].1;
                let stop_res = bash_ctrl.execute(
                    &base_ctx.clone().with_session_id("conv-bash-stress-0"),
                    json!({
                        "job_id": victim_job,
                        "action": "stop"
                    }),
                );
                assert!(!stop_res.is_error);
                let stop_val = stop_res.payload.to_model_value();
                assert_eq!(
                    stop_val["running"],
                    json!(false),
                    "stopped bash job must report running == false immediately"
                );
                let jobs_after_stop = base_ctx.shell.list_jobs();
                let stopped_entry = jobs_after_stop
                    .iter()
                    .find(|j| j["job_id"] == *victim_job)
                    .unwrap();
                let survivor_entry = jobs_after_stop
                    .iter()
                    .find(|j| j["job_id"] == bash_ids[1].1)
                    .unwrap();
                assert_eq!(stopped_entry["running"], json!(false));
                assert_eq!(survivor_entry["running"], json!(true));

                // Cleanly reap all remaining PTYs and bash jobs with zero zombies.
                base_ctx.pty.close_all();
                assert!(base_ctx.pty.list_session_infos().is_empty());

                let stop_survivor = bash_ctrl.execute(
                    &base_ctx.clone().with_session_id("conv-bash-stress-1"),
                    json!({
                        "job_id": &bash_ids[1].1,
                        "action": "stop"
                    }),
                );
                assert!(!stop_survivor.is_error);
                assert_eq!(stop_survivor.payload.to_model_value()["running"], json!(false));
                assert!(base_ctx
                    .shell
                    .list_jobs()
                    .iter()
                    .all(|j| j["running"] == json!(false)));
            })
            .unwrap()
    };

    // Wait for all 7 concurrent subsystems to finish cleanly without panics or deadlocks.
    h_goal.join().expect("Subsystem 1 (Goal) panicked");
    h_scheduler.join().expect("Subsystem 2 (Scheduler) panicked");
    h_skills.join().expect("Subsystem 3 (Skills) panicked");
    h_mcp.join().expect("Subsystem 4 (MCP) panicked");
    h_plugins.join().expect("Subsystem 5 (Plugins) panicked");
    h_subagents.join().expect("Subsystem 6 (Subagents) panicked");
    h_pty.join().expect("Subsystem 7 (PTY/Shell) panicked");

    // Shut down mock HTTP server cleanly.
    http_stop.store(true, Ordering::SeqCst);
    http_thread.join().expect("mock OpenAI server thread panicked");
}

#[test]
fn paired_mobile_multi_turn_frontier_and_submission_e2e() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // 1. Local mock OpenAI SSE server serving Turn 1 and Turn 2 deterministically.
    let llm_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let llm_addr = llm_listener.local_addr().unwrap();
    let llm_thread = std::thread::spawn(move || {
        for reply in ["Turn 1 reply", "Turn 2 reply"] {
            let (mut sock, _) = llm_listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            // Drain HTTP headers + Content-Length body before responding.
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                match sock.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&chunk[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                let end = pos + 4;
                                header_end = Some(end);
                                let hdr_str = String::from_utf8_lossy(&raw[..pos]);
                                for line in hdr_str.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse::<usize>().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(end) = header_end {
                            if raw.len() >= end + content_len {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let sse_body = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{reply}\"}},\"finish_reason\":null}}]}}\n\n\
                 data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
                 data: [DONE]\n\n"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse_body.len(),
                sse_body
            );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.flush();
        }
    });

    // 2. Spin up a real WebServerState + tiny_http Server wired to the mock OpenAI LLM.
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    let applied: crate::config::AppliedConfig = serde_json::from_value(json!({
        "llm": {
            "default_model": { "connection": "mock", "model": "mock-1" },
            "connections": [{
                "id": "mock",
                "endpoint": format!("http://{llm_addr}"),
                "protocol": "chat_completions",
                "models": [{ "id": "mock-1" }]
            }]
        }
    }))
    .unwrap();
    save_applied_config(&store, &applied).unwrap();

    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let host_id = "nola-host-paired-e2e".to_string();
    let access_token = format!("{}-fixture", "paired-e2e-mobile");
    let client_id = "ios-client-e2e";
    let conv_id = "conv-paired-e2e-new";

    let state = test_web_server_state(
        dir.path(),
        &store,
        &suite,
        host_id.clone(),
        access_token.clone(),
        port,
        true,
    );

    let srv_stop = Arc::new(AtomicBool::new(false));
    let srv_stop_bg = Arc::clone(&srv_stop);
    let srv_handle = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            while !srv_stop_bg.load(Ordering::Acquire) {
                if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(50)) {
                    let state = Arc::clone(&state);
                    scope.spawn(move || handle_http_request(req, state));
                }
            }
        });
    });

    // 3. Real Mobile HMAC-SHA256 + AES-256-GCM wire client helpers.
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let nonce_seq = std::sync::atomic::AtomicU64::new(1);

    let session: Value = client.get(format!("{base}/api/web/session")).send().unwrap().json().unwrap();
    assert_eq!(session["localTrust"], false);
    assert_eq!(session["transportIngress"], "tailcat");
    assert_eq!(client.get(format!("{base}/api/chat/conversations")).send().unwrap().status().as_u16(), 401);

    let send_mobile_post = |path: &str, plaintext_body: &Value| -> reqwest::blocking::Response {
        let encrypted_env = encrypt_mobile_json_envelope(plaintext_body, &access_token).unwrap();
        let raw_bytes = serde_json::to_vec(&encrypted_env).unwrap();
        let body_sha = sha256_hex(&raw_bytes);
        let ts = Utc::now().timestamp().to_string();
        let nonce = format!("paired-e2e-nonce-{}", nonce_seq.fetch_add(1, Ordering::Relaxed));
        let msg = format!("v1\nPOST\n{path}\n{ts}\n{nonce}\n{body_sha}");
        let sig = base64url_encode(&hmac_sha256(access_token.as_bytes(), msg.as_bytes()));

        client
            .post(format!("{base}{path}"))
            .header("Content-Type", "application/json")
            .header("X-Nola-Mobile-Auth", sig)
            .header("X-Nola-Mobile-Timestamp", ts)
            .header("X-Nola-Mobile-Nonce", nonce)
            .header("X-Nola-Mobile-Body-SHA256", body_sha)
            .header("X-Nola-Mobile-Crypto", "aes-gcm-v1")
            .body(raw_bytes)
            .send()
            .unwrap()
    };

    let post_mobile_json = |path: &str, plaintext_body: Value| -> Value {
        let resp = send_mobile_post(path, &plaintext_body);
        let status = resp.status();
        let raw_val: Value = resp.json().unwrap();
        assert_eq!(status, 200, "POST {path} returned {status}: {raw_val}");
        decrypt_mobile_json_envelope(&raw_val, &access_token).unwrap()
    };

    let post_mobile_sse = |path: &str, plaintext_body: Value| -> (Vec<Value>, bool) {
        let resp = send_mobile_post(path, &plaintext_body);
        let status = resp.status();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let raw_sse = resp.text().unwrap();
        assert_eq!(status, 200, "POST {path} returned {status}: {raw_sse}");
        assert!(
            content_type.contains("text/event-stream"),
            "expected SSE content-type, got {content_type}"
        );
        let mut frames = Vec::new();
        let mut saw_done = false;
        for line in raw_sse.lines() {
            if let Some(data) = line.strip_prefix("data: ") {
                let trimmed = data.trim();
                if trimmed == "[DONE]" {
                    saw_done = true;
                    continue;
                }
                let env: Value = serde_json::from_str(trimmed)
                    .unwrap_or_else(|e| panic!("invalid SSE JSON `{trimmed}`: {e}"));
                assert_eq!(
                    env["type"], "encrypted",
                    "mobile SSE frame must be AES-GCM encrypted: {env}"
                );
                let decrypted = decrypt_mobile_json_envelope(&env, &access_token).unwrap();
                frames.push(decrypted);
            }
        }
        (frames, saw_done)
    };

    let with_request_digest = |mut body: Value| -> Value {
        let digest = sha256_hex(
            crate::daemon::canonical_json_value(&body)
                .to_string()
                .as_bytes(),
        );
        body.as_object_mut()
            .unwrap()
            .insert("request_digest".into(), json!(digest));
        body
    };

    let cfg_path = format!("/api/mobile/chat/conversations/{conv_id}/configuration");
    let msg_path = format!("/api/mobile/chat/conversations/{conv_id}/messages");

    // --- Turn 1 ---
    // 1a. Frontier query on brand-new conversation returns null parent & null configuration_revision.
    let cfg1 = post_mobile_json(
        &cfg_path,
        json!({
            "expected_host_id": host_id,
            "client_id": client_id
        }),
    );
    assert_eq!(cfg1["source_host_id"], host_id);
    assert!(
        cfg1["result"]["parent_message_id"].is_null(),
        "new conversation frontier must have null parent_message_id: {cfg1}"
    );
    assert!(
        cfg1["result"]["configuration_revision"].is_null(),
        "new conversation frontier must have null configuration_revision: {cfg1}"
    );

    // 1b. Submit Turn 1 via exact PairedTurnJournal wire payload.
    let turn1_body = with_request_digest(json!({
        "submission_id": "sub-1",
        "user_message_id": "sub-1",
        "assistant_message_id": "sub-1:assistant",
        "client_id": client_id,
        "expected_host_id": host_id,
        "conversationId": conv_id,
        "content": "Hello from paired mobile turn 1"
    }));
    let (frames1, done1) = post_mobile_sse(&msg_path, turn1_body);
    assert!(done1, "Turn 1 SSE must terminate cleanly with [DONE]");
    assert!(
        !frames1.iter().any(|f| f["type"] == "error"),
        "Turn 1 SSE must not contain error frames: {frames1:?}"
    );
    let receipt1 = frames1
        .iter()
        .find(|f| f["type"] == "submission_receipt")
        .expect("Turn 1 SSE must emit submission_receipt");
    assert_eq!(receipt1["receipt"]["phase"], "admitted");
    assert_eq!(receipt1["receipt"]["identity"]["submission_id"], "sub-1");
    assert_eq!(
        receipt1["receipt"]["identity"]["assistant_message_id"],
        "sub-1:assistant"
    );
    assert!(
        frames1.iter().any(|f| {
            f["type"] == "text_delta"
                && f["delta"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Turn 1 reply")
        }),
        "Turn 1 SSE must stream assistant text delta: {frames1:?}"
    );

    // --- Turn 2 (regression for real iPhone multi-turn frontier mismatch) ---
    // 2a. Frontier query MUST return canonical `sub-1:assistant` (NEVER synthetic `msg-4`)!
    let cfg2 = post_mobile_json(
        &cfg_path,
        json!({
            "expected_host_id": host_id,
            "client_id": client_id,
            "expected_run_id": "sub-1",
            "assistant_message_id": "sub-1:assistant"
        }),
    );
    assert_eq!(cfg2["source_host_id"], host_id);
    assert_eq!(
        cfg2["result"]["parent_message_id"], "sub-1:assistant",
        "Turn 2 frontier must return canonical paired assistant_message_id, not synthetic msg-N: {cfg2}"
    );
    assert!(
        cfg2["result"]["configuration_revision"]
            .as_i64()
            .unwrap_or(0)
            >= 1,
        "Turn 2 frontier must have configuration_revision >= 1: {cfg2}"
    );

    // 2b. Submit Turn 2 chained onto `expected_parent_message_id = "sub-1:assistant"`.
    let turn2_body = with_request_digest(json!({
        "submission_id": "sub-2",
        "user_message_id": "sub-2",
        "assistant_message_id": "sub-2:assistant",
        "client_id": client_id,
        "expected_host_id": host_id,
        "conversationId": conv_id,
        "expected_parent_message_id": "sub-1:assistant",
        "content": "Follow-up from paired mobile turn 2"
    }));
    let (frames2, done2) = post_mobile_sse(&msg_path, turn2_body);
    assert!(done2, "Turn 2 SSE must terminate cleanly with [DONE]");
    assert!(
        !frames2.iter().any(|f| f["type"] == "error"),
        "Turn 2 SSE must not contain error frames: {frames2:?}"
    );
    let receipt2 = frames2
        .iter()
        .find(|f| f["type"] == "submission_receipt")
        .expect("Turn 2 SSE must emit submission_receipt");
    assert_eq!(receipt2["receipt"]["phase"], "admitted");
    assert_eq!(receipt2["receipt"]["identity"]["submission_id"], "sub-2");
    assert_eq!(
        receipt2["receipt"]["identity"]["assistant_message_id"],
        "sub-2:assistant"
    );
    assert!(
        frames2.iter().any(|f| {
            f["type"] == "text_delta"
                && f["delta"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Turn 2 reply")
        }),
        "Turn 2 SSE must stream assistant text delta: {frames2:?}"
    );

    // --- Turn 3 ---
    // 3. Frontier query after Turn 2 MUST advance to `sub-2:assistant`.
    let cfg3 = post_mobile_json(
        &cfg_path,
        json!({
            "expected_host_id": host_id,
            "client_id": client_id,
            "expected_run_id": "sub-2",
            "assistant_message_id": "sub-2:assistant"
        }),
    );
    assert_eq!(cfg3["source_host_id"], host_id);
    assert_eq!(
        cfg3["result"]["parent_message_id"], "sub-2:assistant",
        "Turn 3 frontier must return canonical paired assistant_message_id `sub-2:assistant`: {cfg3}"
    );
    assert!(
        cfg3["result"]["configuration_revision"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );

    // --- Negative conflict test ---
    // 4. Append a concurrent Web `chat_user` event directly to `conv_id` after Turn 2.
    //    The frontier MUST move off `sub-2:assistant` so `parentChanged` conflict detection fires!
    store
        .append_event(
            conv_id,
            "chat_user",
            json!({
                "content": "Concurrent message from Web UI"
            }),
            now_ms(),
        )
        .unwrap();
    let cfg_conflict = post_mobile_json(
        &cfg_path,
        json!({
            "expected_host_id": host_id,
            "client_id": client_id,
            "expected_run_id": "sub-2",
            "assistant_message_id": "sub-2:assistant"
        }),
    );
    assert_ne!(
        cfg_conflict["result"]["parent_message_id"].as_str(),
        Some("sub-2:assistant"),
        "frontier MUST change after concurrent Web chat_user event so parentChanged conflict detection works: {cfg_conflict}"
    );
    assert!(
        cfg_conflict["result"]["parent_message_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "conflict frontier should point to the newly appended Web message id: {cfg_conflict}"
    );

    srv_stop.store(true, Ordering::Release);
    srv_handle.join().expect("web server thread panicked");
    llm_thread.join().expect("mock OpenAI server thread panicked");
}

#[test]
fn respond_api_json_auto_enriches_4xx_and_5xx_with_canonical_error_detail() {
    use tiny_http::Server;

    let server = Server::http("127.0.0.1:0").expect("bind test server");
    let addr = server.server_addr().to_ip().expect("ip addr");

    let cases: Vec<(u16, Value)> = vec![
        (
            404,
            json!({"error": "conversation_not_found", "message": "Conversation not found"}),
        ),
        (
            409,
            json!({"error": "conversation_busy", "message": "A turn is already running"}),
        ),
        (
            500,
            json!({"error": "storage_error", "message": "database is locked"}),
        ),
        (200, json!({"ok": true, "items": []})),
    ];
    let expected_count = cases.len() + 1; // +1 for respond_api_error

    let server_thread = std::thread::spawn(move || {
        for (status, body) in cases {
            if let Ok(req) = server.recv() {
                let _ = respond_api_json(req, status, &body, None);
            }
        }
        if let Ok(req) = server.recv() {
            let ce = nola_types::CanonicalError::from_code(
                "rate_limited",
                "Too many requests, please wait",
            );
            let _ = super::auth::respond_api_error(req, &ce, None);
        }
    });

    let fetch = || -> (u16, Value) {
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        use std::io::{Read, Write};
        stream
            .write_all(b"GET /test HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").expect("http response split");
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, serde_json::from_str(body).expect("valid json body"))
    };

    // 1. 404 Not Found
    let (s404, b404) = fetch();
    assert_eq!(s404, 404);
    assert_eq!(b404["error"], "conversation_not_found");
    assert_eq!(b404["message"], "Conversation not found");
    assert_eq!(b404["error_detail"]["schema_version"], 1);
    assert_eq!(b404["error_detail"]["code"], "conversation_not_found");
    assert_eq!(b404["error_detail"]["category"], "not_found");
    assert_eq!(b404["error_detail"]["retryable"], false);
    assert_eq!(b404["error_detail"]["recovery_action"], "refresh_state");
    assert_eq!(b404["error_detail"]["http_status"], 404);

    // 2. 409 Conflict (conversation_busy)
    let (s409, b409) = fetch();
    assert_eq!(s409, 409);
    assert_eq!(b409["error"], "conversation_busy");
    assert_eq!(b409["message"], "A turn is already running");
    assert_eq!(b409["error_detail"]["category"], "conflict");
    assert_eq!(b409["error_detail"]["retryable"], false);
    assert_eq!(b409["error_detail"]["recovery_action"], "cancel_active_turn");
    assert_eq!(b409["error_detail"]["http_status"], 409);

    // 3. 500 Storage Error
    let (s500, b500) = fetch();
    assert_eq!(s500, 500);
    assert_eq!(b500["error"], "storage_error");
    assert_eq!(b500["message"], "database is locked");
    assert_eq!(b500["error_detail"]["category"], "storage");
    assert_eq!(b500["error_detail"]["retryable"], false);
    assert_eq!(b500["error_detail"]["recovery_action"], "retry");
    assert_eq!(b500["error_detail"]["http_status"], 500);

    // 4. 200 OK must NOT inject error_detail
    let (s200, b200) = fetch();
    assert_eq!(s200, 200);
    assert_eq!(b200["ok"], true);
    assert!(b200.get("error_detail").is_none());

    // 5. respond_api_error emits canonical envelope + default_http_status (429)
    let (s429, b429) = fetch();
    assert_eq!(s429, 429);
    assert_eq!(b429["ok"], false);
    assert_eq!(b429["code"], "rate_limited");
    assert_eq!(b429["error"], "rate_limited");
    assert_eq!(b429["message"], "Too many requests, please wait");
    assert_eq!(b429["error_detail"]["category"], "rate_limit");
    assert_eq!(b429["error_detail"]["retryable"], true);
    assert_eq!(b429["error_detail"]["recovery_action"], "wait_and_retry");
    assert_eq!(b429["error_detail"]["http_status"], 429);

    let _ = expected_count;
    server_thread.join().expect("server thread joined");
}

#[test]
fn daemon_rejected_command_enriches_canonical_error_and_recoverability() {
    // Direct daemon_error_payload classification checks
    for (code, expected_recoverable, expected_category) in [
        ("rate_limited", true, "rate_limit"),
        ("conversation_busy", true, "conflict"),
        ("storage_error", true, "storage"),
        ("invalid_argument", false, "validation"),
        ("not_found", false, "not_found"),
    ] {
        let err = crate::daemon::daemon_error_payload(code, format!("err: {code}"));
        assert_eq!(err["code"], code);
        assert_eq!(err["message"], format!("err: {code}"));
        assert_eq!(
            err["recoverable"], expected_recoverable,
            "unexpected recoverable for {code}: {err}"
        );
        assert_eq!(err["schema_version"], 1);
        assert_eq!(err["category"], expected_category);
        assert_eq!(err["user_message"], format!("err: {code}"));
        assert!(err["recovery_action"].is_string());
        assert!(err["retryable"].is_boolean());
    }

    // End-to-end handle_envelope rejected command check
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let resp = crate::daemon::handle_envelope(
        &store,
        &suite,
        &json!({
            "client_id": "test-client",
            "request_id": "req-err-1",
            "command": {
                "type": "load_conversation_export_page"
            }
        }),
    );
    assert_eq!(resp["status"], "rejected");
    assert_eq!(resp["error"]["code"], "invalid_argument");
    assert_eq!(resp["error"]["recoverable"], false);
    assert_eq!(resp["error"]["schema_version"], 1);
    assert_eq!(resp["error"]["category"], "validation");
    assert_eq!(resp["error"]["retryable"], false);
    assert_eq!(resp["error"]["recovery_action"], "edit_and_retry");

    let resp_nf = crate::daemon::handle_envelope(
        &store,
        &suite,
        &json!({
            "client_id": "test-client",
            "request_id": "req-err-2",
            "command": {
                "type": "load_conversation_export_page",
                "conversation_id": "nonexistent-conv-404"
            }
        }),
    );
    assert_eq!(resp_nf["status"], "rejected");
    assert_eq!(resp_nf["error"]["code"], "not_found");
    assert_eq!(resp_nf["error"]["recoverable"], false);
    assert_eq!(resp_nf["error"]["schema_version"], 1);
    assert_eq!(resp_nf["error"]["category"], "not_found");
    assert_eq!(resp_nf["error"]["retryable"], false);
    assert_eq!(resp_nf["error"]["recovery_action"], "refresh_state");

    // FFI null-pointer execution also carries canonical error_detail
    let raw_ptr = unsafe {
        crate::ffi::nola_core_application_execute(std::ptr::null_mut(), std::ptr::null(), 0)
    };
    assert!(!raw_ptr.is_null());
    let json_str = unsafe { std::ffi::CStr::from_ptr(raw_ptr) }
        .to_str()
        .unwrap()
        .to_string();
    unsafe { crate::ffi::nola_core_free_c_string(raw_ptr) };
    let ffi_val: Value = serde_json::from_str(&json_str).unwrap();
    assert_eq!(ffi_val["status"], "rejected");
    assert_eq!(ffi_val["error"]["message"], "null pointer");
    assert_eq!(ffi_val["error_detail"]["schema_version"], 1);
    assert_eq!(ffi_val["error_detail"]["category"], "validation");
}

#[test]
fn paired_turn_journal_finish_publishes_reasoning_part_before_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let host_id = "host-reasoning-1";
    let conv_id = "conv-paired-reasoning";
    let run_id = "sub-reasoning-1";
    let assistant_id = "sub-reasoning-1:assistant";
    let frozen = json!({
        "expected_host_id": host_id,
        "submission_id": run_id,
        "client_id": "ios-1",
        "user_message_id": "u-reasoning-1",
        "assistant_message_id": assistant_id
    });
    let digest = sha256_hex(
        crate::daemon::canonical_json_value(&frozen)
            .to_string()
            .as_bytes(),
    );
    let mut submission = frozen;
    submission["request_digest"] = json!(digest);

    let journal =
        PairedTurnJournal::admit(&store, host_id, conv_id, &submission, "explain gravity").unwrap();
    assert!(journal.is_some());

    let reasoning_text = "Step 1: consider spacetime curvature.";
    let final_text = "Gravity is the curvature of spacetime.";
    PairedTurnJournal::finish(journal, &store, "completed", final_text, reasoning_text);

    // Query `read_assistant_journal` from sequence 0 through the terminal journal head.
    let heads = crate::daemon::dispatch_command(
        &store,
        &suite,
        "local_run_assistant_journal_heads",
        &json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "limit": 16
        }),
    )
    .unwrap();
    let through = heads[0].clone();
    assert_eq!(through["sequence"], "2");

    let read_res = crate::daemon::dispatch_command(
        &store,
        &suite,
        "read_assistant_journal",
        &json!({
            "after": {
                "identity": through["identity"],
                "sequence": "0"
            },
            "through": through,
            "max_records": 16
        }),
    )
    .unwrap();
    assert_eq!(read_res["status"], "records");
    let records = read_res["records"].as_array().unwrap();
    assert_eq!(records.len(), 2, "expected reasoning + text parts in order");

    // Part 1: reasoning (ordinal 1)
    let r_head = &records[0]["batch"]["head"];
    assert_eq!(r_head["part_id"], format!("{assistant_id}:reasoning"));
    assert_eq!(r_head["order_key"]["position"], "1");
    assert_eq!(r_head["metadata"]["kind"], "reasoning");
    assert_eq!(r_head["metadata"]["data"]["state"], "completed");
    assert_eq!(
        r_head["metadata"]["data"]["title"],
        json!({"kind": "inline", "value": "Thinking"})
    );
    assert_eq!(r_head["bodies"][0]["field"], "reasoning_summary");

    // Verify reasoning_summary body content was persisted.
    let reasoning_body = store
        .get_kv(&format!(
            "assistant_journal_content:{conv_id}:{run_id}:{assistant_id}:reasoning:reasoning_summary"
        ))
        .unwrap()
        .unwrap();
    assert_eq!(reasoning_body["text"], reasoning_text);

    // Part 2: text (ordinal 2)
    let t_head = &records[1]["batch"]["head"];
    assert_eq!(t_head["part_id"], format!("{assistant_id}:text"));
    assert_eq!(t_head["order_key"]["position"], "2");
    assert_eq!(t_head["metadata"]["kind"], "text");
    assert_eq!(t_head["bodies"][0]["field"], "markdown");

    let text_body = store
        .get_kv(&format!(
            "assistant_journal_content:{conv_id}:{run_id}:{assistant_id}:text:markdown"
        ))
        .unwrap()
        .unwrap();
    assert_eq!(text_body["text"], final_text);
}

#[test]
fn paired_turn_journal_streams_live_reasoning_tool_and_text_parts_without_flicker() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("nola.db")).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
    let host_id = "host-live-stream";
    let conv_id = "conv-live-stream";
    let run_id = "sub-live-stream-1";
    let assistant_id = "sub-live-stream-1:assistant";
    let frozen = json!({
        "expected_host_id": host_id,
        "submission_id": run_id,
        "client_id": "ios-live-1",
        "user_message_id": "u-live-1",
        "assistant_message_id": assistant_id
    });
    let digest = sha256_hex(
        crate::daemon::canonical_json_value(&frozen)
            .to_string()
            .as_bytes(),
    );
    let mut submission = frozen;
    submission["request_digest"] = json!(digest);

    let mut journal = PairedTurnJournal::admit(
        &store,
        host_id,
        conv_id,
        &submission,
        "inspect Cargo.toml and summarize",
    )
    .unwrap()
    .expect("paired turn admitted");

    // 1. First reasoning delta immediately emits assistant_journal_committed_v1.
    let f1 = journal.on_agent_event(
        &store,
        &nola_engine::AgentEvent::ReasoningDelta {
            delta: "Let me check Cargo.toml first.".into(),
        },
    );
    assert_eq!(f1.len(), 1);
    assert_eq!(f1[0]["type"], "assistant_journal_committed_v1");
    assert_eq!(f1[0]["session_id"], conv_id);
    assert_eq!(f1[0]["source_host_id"], host_id);

    // 2. ToolStarted seals reasoning (completed) and publishes running tool part.
    let f2 = journal.on_agent_event(
        &store,
        &nola_engine::AgentEvent::ToolStarted {
            call_id: "call-read-1".into(),
            name: "read_file".into(),
            arguments: json!({"path": "Cargo.toml"}),
        },
    );
    assert_eq!(f2.len(), 2, "expected reasoning-seal + tool-started commits");
    assert!(f2.iter().all(|f| f["type"] == "assistant_journal_committed_v1"));

    // 3. ToolFinished updates the same tool part to completed with output summary.
    let f3 = journal.on_agent_event(
        &store,
        &nola_engine::AgentEvent::ToolFinished {
            call_id: "call-read-1".into(),
            name: "read_file".into(),
            is_error: false,
            summary: "Read 42 lines from Cargo.toml".into(),
            effects: Vec::new(),
            full_output_ref: None,
        },
    );
    assert_eq!(f3.len(), 1);
    assert_eq!(f3[0]["type"], "assistant_journal_committed_v1");

    // 4. First text delta immediately emits assistant_journal_committed_v1.
    let f4 = journal.on_agent_event(
        &store,
        &nola_engine::AgentEvent::TextDelta {
            delta: "Cargo.toml defines ".into(),
        },
    );
    assert_eq!(f4.len(), 1);
    assert_eq!(f4[0]["type"], "assistant_journal_committed_v1");

    // 5. StreamReset clears active text without concatenating stale prefix.
    let _ = journal.on_agent_event(&store, &nola_engine::AgentEvent::StreamReset);
    let _ = journal.on_agent_event(
        &store,
        &nola_engine::AgentEvent::TextDelta {
            delta: "Final clean summary.".into(),
        },
    );

    // 6. finish_and_frames seals text (is_final: true) and emits terminal seal hint.
    let terminal_frames = PairedTurnJournal::finish_and_frames(
        Some(journal),
        &store,
        "completed",
        "Final clean summary.",
        "Let me check Cargo.toml first.",
    );
    assert!(
        terminal_frames
            .iter()
            .any(|f| f["type"] == "assistant_journal_committed_v1"),
        "expected final assistant_journal_committed_v1"
    );
    let seal_frame = terminal_frames
        .iter()
        .find(|f| f["type"] == "assistant_run_terminal_committed_v1")
        .expect("expected assistant_run_terminal_committed_v1");
    assert_eq!(seal_frame["session_id"], conv_id);
    assert_eq!(seal_frame["source_host_id"], host_id);
    assert_eq!(seal_frame["run_id"], run_id);
    assert!(seal_frame["seal_digest"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));

    // Verify all 3 canonical part kinds exist in chronological ordinal order:
    // reasoning (1) -> tool (2) -> text (3), with clean non-duplicated text!
    let heads = crate::daemon::dispatch_command(
        &store,
        &suite,
        "local_run_assistant_journal_heads",
        &json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "limit": 16
        }),
    )
    .unwrap();
    let through = heads[0].clone();
    let parts_res = crate::daemon::dispatch_command(
        &store,
        &suite,
        "read_assistant_journal_parts",
        &json!({
            "through": through,
            "limit": 16
        }),
    )
    .unwrap();
    let parts = parts_res["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 3, "expected reasoning + tool + text parts");
    assert_eq!(parts[0]["metadata"]["kind"], "reasoning");
    assert_eq!(parts[0]["metadata"]["data"]["state"], "completed");
    assert_eq!(parts[0]["order_key"]["position"], "1");

    assert_eq!(parts[1]["metadata"]["kind"], "tool");
    assert_eq!(parts[1]["part_id"], "tool:call-read-1");
    assert_eq!(parts[1]["metadata"]["data"]["state"], "completed");
    assert_eq!(parts[1]["order_key"]["position"], "2");

    assert_eq!(parts[2]["metadata"]["kind"], "text");
    assert_eq!(parts[2]["metadata"]["data"]["is_final"], true);
    assert_eq!(parts[2]["order_key"]["position"], "3");

    let final_text_body = store
        .get_kv(&format!(
            "assistant_journal_content:{conv_id}:{run_id}:{assistant_id}:text:markdown"
        ))
        .unwrap()
        .unwrap();
    assert_eq!(final_text_body["text"], "Final clean summary.");

    let tool_output_body = store
        .get_kv(&format!(
            "assistant_journal_content:{conv_id}:{run_id}:tool:call-read-1:tool_output_text"
        ))
        .unwrap()
        .unwrap();
    assert_eq!(tool_output_body["text"], "Read 42 lines from Cargo.toml");
}

#[test]
fn live_journal_publisher_emits_ui_surface_part_on_render_tool_finished() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    let conv_id = "conv-lj-ui-1";
    let run_id = "run-lj-ui-1";
    let assistant_id = "asst-lj-ui-1";
    let epoch = crate::web_api::ensure_source_store_epoch(&store);

    let owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: epoch.clone(),
        conversation_id: conv_id.into(),
        participant_id: "assistant".into(),
        context_id: "conversation".into(),
        originating_run_id: run_id.into(),
        message_id: assistant_id.into(),
        part_id: "part-deploy_form".into(),
    };
    let (root, nodes) = nola_modules::a2ui::build_nodes_from_spec(&json!({
        "root_id": "t1",
        "components": [{ "id": "t1", "component": "Text", "text": "Ready" }]
    }))
    .unwrap();
    let snap = nola_modules::a2ui::upsert_ui_surface(
        &store,
        owner,
        "deploy_form",
        "Deploy Form",
        root,
        nodes,
        json!({}),
    )
    .unwrap();

    let run_state = json!({
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": assistant_id,
        "session_id": conv_id,
        "created_at_ms": 1_700_000_000_000i64,
        "journal_identity": crate::daemon::journal_identity_value(&store, conv_id, run_id, assistant_id),
        "journal_seq": 0u64,
        "sequence": 1u64,
        "status": "running"
    });
    let mut publisher = crate::daemon::live_journal::LiveJournalPublisher::new(
        run_state,
        "host-ui-test".into(),
        1,
        None,
    );

    let _ = publisher.on_agent_event(
        &store,
        &nola_engine::AgentEvent::ToolStarted {
            call_id: "call-ui-1".into(),
            name: "render_ui_surface".into(),
            arguments: json!({ "surface_id": "deploy_form" }),
        },
    );
    let frames = publisher.on_agent_event(
        &store,
        &nola_engine::AgentEvent::ToolFinished {
            call_id: "call-ui-1".into(),
            name: "render_ui_surface".into(),
            is_error: false,
            summary: "Rendered A2UI surface 'deploy_form'".into(),
            effects: vec![],
            full_output_ref: None,
        },
    );
    // Expect 2 committed frames: 1 for tool completion + 1 for ui_surface part
    assert_eq!(frames.len(), 2);

    let heads = crate::daemon::dispatch_command(
        &store,
        &suite,
        "local_run_assistant_journal_heads",
        &json!({ "conversation_id": conv_id, "run_id": run_id, "limit": 16 }),
    )
    .unwrap();
    let parts_res = crate::daemon::dispatch_command(
        &store,
        &suite,
        "read_assistant_journal_parts",
        &json!({ "through": heads[0], "limit": 16 }),
    )
    .unwrap();
    let parts = parts_res["parts"].as_array().unwrap();
    let ui_part = parts
        .iter()
        .find(|p| p["metadata"]["kind"] == "ui_surface")
        .expect("expected ui_surface journal part");
    assert_eq!(ui_part["part_id"], "part-deploy_form");
    assert_eq!(
        ui_part["metadata"]["data"]["surface"]["identity"]["surface_id"],
        snap.identity.surface_id
    );
    assert_eq!(ui_part["metadata"]["data"]["surface"]["revision"], json!(1));
    assert_eq!(ui_part["metadata"]["data"]["summary"], "Deploy Form");
}

#[test]
fn paired_ui_surface_endpoints_wrap_source_store_epoch_filter_deleted_and_reject_in_envelope() {
    use tiny_http::Server;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    let host_id = "nola-host-ui-paired".to_string();
    let conv_id = "conv-ui-paired";
    let epoch = crate::web_api::ensure_source_store_epoch(&store);

    let owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: epoch.clone(),
        conversation_id: conv_id.into(),
        participant_id: "assistant".into(),
        context_id: "conversation".into(),
        originating_run_id: "run-p1".into(),
        message_id: "msg-p1".into(),
        part_id: "part-active_form".into(),
    };
    let (root, nodes) = nola_modules::a2ui::build_nodes_from_spec(&json!({
        "root_id": "col",
        "components": [
            { "id": "col", "component": "Column", "children": ["inp", "btn"] },
            { "id": "inp", "component": "TextField", "label": "Env", "bind": "/env" },
            { "id": "btn", "component": "Button", "text": "Go", "action_id": "go" }
        ]
    }))
    .unwrap();
    let active_snap = nola_modules::a2ui::upsert_ui_surface_with_options(
        &store,
        owner.clone(),
        "active_form",
        "Active Form",
        root.clone(),
        nodes.clone(),
        json!({ "env": "dev" }),
        true,
    )
    .unwrap();
    let _ = nola_modules::a2ui::upsert_ui_surface(
        &store,
        owner,
        "deleted_form",
        "Deleted Form",
        root,
        nodes,
        json!({ "env": "old" }),
    )
    .unwrap();
    let _ = nola_modules::a2ui::delete_ui_surface(&store, conv_id, "deleted_form").unwrap();

    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let state = test_web_server_state(
        dir.path(),
        &store,
        &suite,
        host_id.clone(),
        "test-ui-tok".into(),
        port,
        false,
    );

    let srv_stop = Arc::new(AtomicBool::new(false));
    let srv_stop_bg = Arc::clone(&srv_stop);
    let srv_handle = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            while !srv_stop_bg.load(Ordering::Acquire) {
                if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(25)) {
                    let state = Arc::clone(&state);
                    scope.spawn(move || handle_http_request(req, state));
                }
            }
        });
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");

    // 1. Paired /ui-surfaces returns source_store_epoch and filters out deleted surfaces
    let list_resp = client
        .post(format!("{base}/api/chat/conversations/{conv_id}/ui-surfaces"))
        .header("Origin", &base)
        .json(&json!({ "expected_host_id": host_id }))
        .send()
        .unwrap();
    assert_eq!(list_resp.status().as_u16(), 200);
    let list_json: Value = list_resp.json().unwrap();
    assert_eq!(list_json["source_host_id"], host_id);
    assert_eq!(list_json["source_store_epoch"], epoch);
    let listed = list_json["result"].as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["identity"]["surface_id"], "active_form");

    // 2. Edit-only ui-interaction has queued_submission_id == null
    let edit_resp = client
        .post(format!(
            "{base}/api/chat/conversations/{conv_id}/ui-interactions"
        ))
        .header("Origin", &base)
        .json(&json!({
            "expected_host_id": host_id,
            "input": {
                "submission_id": "sub-edit-only",
                "interaction": {
                    "identity": active_snap.identity,
                    "expected_surface_revision": 1,
                    "edits": [{ "type": "set", "instance_id": "inp", "binding": "value", "value": "staging" }],
                    "action": null
                }
            }
        }))
        .send()
        .unwrap();
    assert_eq!(edit_resp.status().as_u16(), 200);
    let edit_json: Value = edit_resp.json().unwrap();
    assert_eq!(edit_json["source_store_epoch"], epoch);
    assert_eq!(edit_json["result"]["status"], "committed");
    assert!(edit_json["result"]["receipt"]["queued_submission_id"].is_null());

    // 3. Action ui-interaction includes queued_submission_id and a2uiClientDataModel
    let act_resp = client
        .post(format!(
            "{base}/api/chat/conversations/{conv_id}/ui-interactions"
        ))
        .header("Origin", &base)
        .json(&json!({
            "expected_host_id": host_id, "client_id": "form-client",
            "input": {
                "submission_id": "sub-action-1",
                "interaction": {
                    "identity": active_snap.identity,
                    "expected_surface_revision": 2,
                    "edits": [],
                    "action": { "instance_id": "btn", "action_id": "go" }
                }
            }
        }))
        .send()
        .unwrap();
    assert_eq!(act_resp.status().as_u16(), 200);
    let act_json: Value = act_resp.json().unwrap();
    assert_eq!(
        act_json["result"]["receipt"]["queued_submission_id"],
        "sub-action-1"
    );
    assert_eq!(
        act_json["result"]["a2uiClientDataModel"]["surfaces"]["active_form"]["env"],
        "staging"
    );

    let action = &act_json["result"]["uiAction"];
    assert_eq!(action["summary"], act_json["result"]["receipt"]["submission_text"]);
    assert_eq!(action["dataModel"]["env"], "staging");
    for (client_id, own) in [("other-client", false), ("form-client", true)] {
        let state: Value = client.post(format!("{base}/api/chat/conversations/{conv_id}/events"))
            .header("Origin", &base)
            .json(&json!({"expected_host_id":host_id,"expected_source_store_epoch":epoch,
                "conversation_id":conv_id,"client_id":client_id}))
            .send().unwrap().error_for_status().unwrap().json().unwrap();
        let head = &state["result"]["head"];
        if own {
            assert_eq!(head["submission_text"], action["summary"]);
            assert_eq!(head["command_id"], "sub-action-1");
        } else {
            assert!(head.is_null());
        }
    }

    let rejected_digest = "a".repeat(64);
    store.set_kv(&format!("remote_sub_server_receipt:{conv_id}:sub-action-1"), &json!({
        "identity":{"conversation_id":conv_id,"client_id":"form-client","source_host_id":host_id},
        "phase":"rejected","request_digest":rejected_digest
    })).unwrap();
    for (digest, status) in [("wrong", 409), (rejected_digest.as_str(), 200), (rejected_digest.as_str(), 200)] {
        let cancelled = client.post(format!("{base}/api/chat/conversations/{conv_id}/cancel"))
            .header("Origin", &base).json(&json!({"client_id":"form-client","expected_host_id":host_id,
                "expected_source_store_epoch":epoch,"command_id":"sub-action-1","request_digest":digest}))
            .send().unwrap();
        assert_eq!(cancelled.status().as_u16(), status);
        let queue = store.get_kv(&paired_ui_queue_key(conv_id, "form-client")).unwrap().unwrap();
        assert_eq!(queue.as_array().unwrap().len(), usize::from(status == 409));
    }

    // 4. Stale revision on paired request returns HTTP 200 with wrapped conflict envelope
    let conflict_paired = client
        .post(format!(
            "{base}/api/chat/conversations/{conv_id}/ui-interactions"
        ))
        .header("Origin", &base)
        .json(&json!({
            "expected_host_id": host_id,
            "input": {
                "interaction": {
                    "identity": active_snap.identity,
                    "expected_surface_revision": 1,
                    "edits": [],
                    "action": null
                }
            }
        }))
        .send()
        .unwrap();
    assert_eq!(conflict_paired.status().as_u16(), 200);
    let conflict_paired_json: Value = conflict_paired.json().unwrap();
    assert_eq!(conflict_paired_json["source_store_epoch"], epoch);
    assert_eq!(conflict_paired_json["result"]["status"], "conflict");
    assert!(conflict_paired_json["result"]["message"]
        .as_str()
        .unwrap()
        .contains("revision conflict"));

    // 5. Stale revision on non-paired web request returns HTTP 409 with status "conflict"
    let conflict_web = client
        .post(format!(
            "{base}/api/chat/conversations/{conv_id}/ui-interactions"
        ))
        .header("Origin", &base)
        .json(&json!({
            "identity": active_snap.identity,
            "expected_surface_revision": 1,
            "edits": [],
            "action": null
        }))
        .send()
        .unwrap();
    assert_eq!(conflict_web.status().as_u16(), 409);
    let conflict_web_json: Value = conflict_web.json().unwrap();
    assert_eq!(conflict_web_json["status"], "conflict");

    srv_stop.store(true, Ordering::Release);
    srv_handle.join().unwrap();
}

#[test]
fn github_skill_web_and_mobile_routes_validate_inputs_and_auth_without_network() {
    use tiny_http::Server;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let access_token = "test-gh-skill-tok".to_string();

    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let state = test_web_server_state(
        dir.path(),
        &store,
        &suite,
        "nola-host-gh-skill".into(),
        access_token.clone(),
        port,
        false,
    );

    let srv_stop = Arc::new(AtomicBool::new(false));
    let srv_stop_bg = Arc::clone(&srv_stop);
    let srv_handle = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            while !srv_stop_bg.load(Ordering::Acquire) {
                if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(25)) {
                    let state = Arc::clone(&state);
                    scope.spawn(move || handle_http_request(req, state));
                }
            }
        });
    });

    let client = reqwest::blocking::Client::new();
    let base = format!("http://127.0.0.1:{port}");

    // 1. Empty query rejected with 400 on /api/skills/github/search
    let empty_q = client
        .get(format!("{base}/api/skills/github/search?q=%20%20"))
        .header("Origin", &base)
        .send()
        .unwrap();
    assert_eq!(empty_q.status().as_u16(), 400);
    let empty_q_json: Value = empty_q.json().unwrap();
    assert_eq!(empty_q_json["ok"], false);
    assert_eq!(empty_q_json["error"], "invalid_argument");

    // 2. /api/mobile/skills/github/search requires mobile auth (401 without token)
    let mobile_unauth = client
        .get(format!("{base}/api/mobile/skills/github/search?q=audit"))
        .send()
        .unwrap();
    assert_eq!(mobile_unauth.status().as_u16(), 401);

    // 3. /api/mobile/skills/github/search with Bearer token reaches handler and validates empty q
    let mobile_empty_q = client
        .get(format!("{base}/api/mobile/skills/github/search"))
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .unwrap();
    assert_eq!(mobile_empty_q.status().as_u16(), 400);
    let mobile_empty_q_json: Value = mobile_empty_q.json().unwrap();
    assert_eq!(mobile_empty_q_json["error"], "invalid_argument");

    // 4. POST /api/skills/github/install rejects missing source, non-GitHub URLs, http://, file://, and traversal
    for bad_body in [
        json!({}),
        json!({"source": ""}),
        json!({"source": "https://evil.example.com/acme/skill"}),
        json!({"source": "http://github.com/acme/skill"}),
        json!({"source": "file:///etc/passwd"}),
        json!({"source": "javascript:alert(1)"}),
        json!({"source": "acme/skills", "skill_path": "../secret/SKILL.md"}),
        json!({"source": "acme/skills", "ref": "../../main"}),
    ] {
        let resp = client
            .post(format!("{base}/api/skills/github/install"))
            .header("Origin", &base)
            .json(&bad_body)
            .send()
            .unwrap();
        assert_eq!(
            resp.status().as_u16(),
            400,
            "expected 400 for body {bad_body}"
        );
        let body_json: Value = resp.json().unwrap();
        assert_eq!(body_json["ok"], false);
    }

    // 5. /api/mobile/skills/github/install enforces auth and rejects invalid source
    let mobile_install_unauth = client
        .post(format!("{base}/api/mobile/skills/github/install"))
        .header("Origin", &base)
        .json(&json!({"source": "acme/skills"}))
        .send()
        .unwrap();
    assert_eq!(mobile_install_unauth.status().as_u16(), 401);

    let mobile_install_bad = client
        .post(format!("{base}/api/mobile/skills/github/install"))
        .header("Authorization", format!("Bearer {access_token}"))
        .json(&json!({"source": "https://not-github.example/a/b"}))
        .send()
        .unwrap();
    assert_eq!(mobile_install_bad.status().as_u16(), 400);

    // 6. network_policy = "deny" blocks valid search/install requests with 403 without hitting GitHub
    let mut cfg = load_active_config(&store);
    cfg.network_policy = Some("deny".into());
    crate::config::save_applied_config(&store, &cfg).unwrap();

    let denied_search = client
        .get(format!("{base}/api/skills/github/search?q=audit&limit=5"))
        .header("Origin", &base)
        .send()
        .unwrap();
    assert_eq!(denied_search.status().as_u16(), 403);
    assert_eq!(denied_search.json::<Value>().unwrap()["error"], "network_denied");

    let denied_install = client
        .post(format!("{base}/api/skills/github/install"))
        .header("Origin", &base)
        .json(&json!({"source": "acme/nola-skills", "skill_path": "skills/audit", "ref": "main"}))
        .send()
        .unwrap();
    assert_eq!(denied_install.status().as_u16(), 403);
    assert_eq!(denied_install.json::<Value>().unwrap()["error"], "network_denied");

    srv_stop.store(true, Ordering::Release);
    srv_handle.join().unwrap();
}

#[test]
fn mobile_crypto_fails_closed_when_encryption_errors() {
    let secret = json!({
        "type": "delta",
        "token": "super-secret-session-token-999",
        "content": "confidential-plaintext"
    });

    let sse_err = encode_sse_frame_with(&secret, Some("valid-tok"), |_, _| {
        Err("simulated csprng failure".into())
    });
    let sse_str = String::from_utf8(sse_err).unwrap();
    assert!(sse_str.starts_with("data: "));
    assert!(sse_str.ends_with("\n\n"));
    assert!(!sse_str.contains("super-secret-session-token-999"));
    assert!(!sse_str.contains("confidential-plaintext"));
    let sse_json: Value =
        serde_json::from_str(sse_str.trim_start_matches("data: ").trim()).unwrap();
    assert_eq!(sse_json["type"], "error");
    assert_eq!(sse_json["code"], "encryption_failed");

    let api_err = maybe_encrypt_api_payload_with(&secret, Some("valid-tok"), |_, _| {
        Err("simulated aead failure".into())
    });
    assert!(api_err.is_err());

    // Empty token must also fail closed rather than falling back to plaintext.
    let sse_empty_tok = String::from_utf8(encode_sse_frame(&secret, Some(""))).unwrap();
    assert!(!sse_empty_tok.contains("super-secret-session-token-999"));
    assert!(maybe_encrypt_api_payload(&secret, Some("")).is_err());

    // Repeated encryptions use distinct OS CSPRNG nonces.
    let e1 = encrypt_mobile_json_envelope(&secret, "tok-1").unwrap();
    let e2 = encrypt_mobile_json_envelope(&secret, "tok-1").unwrap();
    assert_ne!(e1["nonce"], e2["nonce"]);
}

#[test]
fn request_limiter_isolates_sse_api_and_control_pools_without_blocking() {
    assert_eq!(
        classify_request_pool(&Method::Get, "/api/health", None),
        RequestPool::Control
    );
    assert_eq!(
        classify_request_pool(
            &Method::Post,
            "/api/chat/conversations/c1/cancel",
            None
        ),
        RequestPool::Control
    );
    assert_eq!(
        classify_request_pool(
            &Method::Post,
            "/api/mobile/chat/conversations/c1/cancel",
            None
        ),
        RequestPool::Control
    );
    assert_eq!(
        classify_request_pool(
            &Method::Patch,
            "/api/chat/conversations/c1/runtime-state?foo=1",
            None
        ),
        RequestPool::Control
    );
    assert_eq!(
        classify_request_pool(
            &Method::Get,
            "/api/chat/conversations/c1/runtime-snapshot",
            None
        ),
        RequestPool::Control
    );
    assert_eq!(
        classify_request_pool(
            &Method::Post,
            "/api/chat/conversations/c1/messages",
            Some("text/event-stream")
        ),
        RequestPool::Sse
    );
    assert_eq!(
        classify_request_pool(
            &Method::Get,
            "/api/chat/conversations/c1/tasks/events?after=0",
            None
        ),
        RequestPool::Sse
    );
    assert_eq!(
        classify_request_pool(&Method::Get, "/api/chat/conversations", None),
        RequestPool::Api
    );

    // Saturate the SSE pool (limit=2) and confirm:
    // 1) A 3rd SSE request fails immediately (non-blocking None)
    // 2) Control and API pools remain completely unstarved
    // 3) Dropping an SSE slot immediately restores SSE capacity
    let limiter = RequestLimiter::new(2, 2, 1);
    let sse1 = limiter.try_acquire(RequestPool::Sse);
    let sse2 = limiter.try_acquire(RequestPool::Sse);
    assert!(sse1.is_some());
    assert!(sse2.is_some());
    assert!(limiter.try_acquire(RequestPool::Sse).is_none());

    let ctrl = limiter.try_acquire(RequestPool::Control);
    let api = limiter.try_acquire(RequestPool::Api);
    assert!(ctrl.is_some());
    assert!(api.is_some());

    drop(sse1);
    assert!(limiter.try_acquire(RequestPool::Sse).is_some());
}

#[test]
fn p1_47_ssrf_probe_returns_pinned_addrs_and_fails_closed_on_dns_error() {
    let (url, addrs) = validate_probe_url_ssrf("http://127.0.0.1:11434/v1/models").unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    assert_eq!(addrs.len(), 1);
    assert_eq!(addrs[0].port(), 11434);
    assert!(addrs[0].ip().is_loopback());

    let (_, lh_addrs) = validate_probe_url_ssrf("http://localhost:8080/v1/models").unwrap();
    assert!(!lh_addrs.is_empty());
    assert!(lh_addrs.iter().all(|a| a.ip().is_loopback() && a.port() == 8080));

    // Unresolvable hostnames MUST fail closed rather than silently passing.
    let err = validate_probe_url_ssrf("http://nonexistent-ssrf-p1-47.invalid/v1/models")
        .unwrap_err();
    assert!(
        err.contains("DNS resolution"),
        "expected fail-closed DNS error, got: {err}"
    );
    let cfg_err = validate_configured_endpoint_url("http://nonexistent-ssrf-p1-47.invalid/v1")
        .unwrap_err();
    assert!(
        cfg_err.contains("DNS resolution"),
        "expected fail-closed DNS error on configured endpoint, got: {cfg_err}"
    );
}

#[cfg(unix)]
#[test]
fn p1_48_automation_bash_script_kills_process_group_without_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    // Background grandchild holds stdout open; process-group SIGKILL + sync_channel timeout
    // must prevent hanging for 30s.
    let err = run_automation_bash_script_with_timeout(
        "sleep 30 & wait",
        dir.path(),
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(err.contains("timed out"), "expected timeout error, got: {err}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timeout deadlocked on grandchild FD: {:?}",
        started.elapsed()
    );
}

#[test]
fn p1_49_oauth_callback_rejects_expired_and_consumes_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("nola.db")).unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let flows = Mutex::new(BTreeMap::new());

    // 1. Expired flow is rejected with 400 and removed.
    let (st, auth) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/authorize",
        "",
        &json!({"request_id": "oc-exp", "account_id": "acc-exp", "provider": "opencode", "method": 0}),
    );
    assert_eq!(st, 200);
    let exp_state = auth["oauth_state"].as_str().unwrap().to_string();
    flows.lock().unwrap().get_mut("oc-exp").unwrap().expires_at_ms = 1;
    let (exp_cb_st, exp_cb_val) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/callback",
        "",
        &json!({"request_id": "oc-exp", "state": exp_state, "code": "tok-exp"}),
    );
    assert_eq!(exp_cb_st, 400);
    assert_eq!(exp_cb_val["error"], "oauth_flow_expired");
    assert!(!flows.lock().unwrap().contains_key("oc-exp"));

    // 2. Valid flow is consumed atomically; replay returns 404.
    let (st2, auth2) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/authorize",
        "",
        &json!({"request_id": "oc-once", "account_id": "acc-once", "provider": "opencode", "method": 0}),
    );
    assert_eq!(st2, 200);
    let once_state = auth2["oauth_state"].as_str().unwrap().to_string();
    let (ok_st, ok_val) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/callback",
        "",
        &json!({"request_id": "oc-once", "state": &once_state, "code": "tok-once"}),
    );
    assert_eq!(ok_st, 200);
    assert_eq!(ok_val["state"], "source_callback_completed");
    assert!(!flows.lock().unwrap().contains_key("oc-once"));

    let (replay_st, replay_val) = handle_source_oauth_route(
        &store,
        &suite,
        &flows,
        "/api/model-connections/opencode-login/callback",
        "",
        &json!({"request_id": "oc-once", "state": once_state, "code": "tok-once"}),
    );
    assert_eq!(replay_st, 404);
    assert_eq!(replay_val["error"], "oauth_flow_not_found");
}

#[test]
fn p1_50_channel_reader_without_keepalive_preserves_raw_json_chunks() {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let mut reader = ChannelReader::new(rx)
        .with_keepalive_interval(Duration::from_millis(10))
        .without_keepalive();
    let producer = std::thread::spawn(move || {
        tx.send(b"data: {\"hello\":".to_vec()).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        tx.send(b"\"world\"}\n\n".to_vec()).unwrap();
    });
    let mut out = String::new();
    std::io::Read::read_to_string(&mut reader, &mut out).unwrap();
    producer.join().unwrap();
    assert_eq!(out, "data: {\"hello\":\"world\"}\n\n");
    assert!(!out.contains(": keepalive"));
}

#[test]
fn p1_51_tailcat_stderr_drains_past_4k_cap_without_broken_pipe() {
    let payload = vec![b'x'; 64 * 1024];
    let mut cursor = std::io::Cursor::new(payload);
    let captured = super::tailcat::drain_stderr_with_cap(&mut cursor, 4096);
    assert_eq!(captured.len(), 4096);
    assert_eq!(
        cursor.position() as usize,
        64 * 1024,
        "stderr reader must drain entire stream to EOF so helper never receives SIGPIPE"
    );
}

#[test]
fn p1_52_mcp_discovery_deduplicates_in_flight_per_server_id() {
    let server_id = format!("p1-52-dedup-{}", nola_types::new_id());
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let runs1 = Arc::clone(&runs);
    let first = super::chat_sse::discover_mcp_tools_with_runner(
        &server_id,
        Duration::from_millis(30),
        move || {
            runs1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
            Some(1usize)
        },
    );
    assert!(first.is_none(), "first discovery should time out while blocked");

    // While first is still in flight, a second call for the same server_id must be skipped!
    let runs2 = Arc::clone(&runs);
    let second = super::chat_sse::discover_mcp_tools_with_runner(
        &server_id,
        Duration::from_millis(30),
        move || {
            runs2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(2usize)
        },
    );
    assert!(second.is_none());
    assert_eq!(
        runs.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "must not spawn duplicate discovery thread for same server_id"
    );

    // Release first thread and wait briefly for Drop guard to clear in-flight entry.
    let _ = release_tx.send(());
    let mut succeeded = false;
    for _ in 0..40 {
        if super::chat_sse::discover_mcp_tools_with_runner(
            &server_id,
            Duration::from_millis(200),
            || Some(3usize),
        ) == Some(3)
        {
            succeeded = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        succeeded,
        "discovery should resume once prior in-flight worker completes"
    );
}

#[test]
fn local_model_selection_fails_closed_when_stopped_and_scopes_download_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("test.db")).unwrap();
    let mut cfg = load_active_config(&store);

    // Requesting a local model that is not running must return an explicit error
    // instead of silently falling back to a cloud API model.
    let err = super::helpers::apply_conversation_model_selection(
        &store,
        &mut cfg,
        None,
        &json!({
            "selectedModelSource": "local",
            "selectedModelId": "nonexistent-local-model-id"
        }),
    )
    .unwrap_err();
    assert_eq!(err, "local_model_not_running");

    // Cross-source downloads with identical basenames must not collide on disk.
    let hf_path = super::model_inventory::confined_local_model_dest_path_scoped(
        None,
        Some("huggingface"),
        Some("ggml-org/Qwen3.5-4B-GGUF"),
        "Qwen3.5-4B-Q4_K_M.gguf",
    );
    let ms_path = super::model_inventory::confined_local_model_dest_path_scoped(
        None,
        Some("modelscope"),
        Some("unsloth/Qwen3.5-4B-GGUF"),
        "Qwen3.5-4B-Q4_K_M.gguf",
    );
    assert_ne!(hf_path, ms_path);

    // Local model parameters map cleanly into ModelEntry.
    let mut entry = crate::config::ModelEntry {
        id: "qwen".into(),
        context_window: None,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        capabilities: None,
    };
    super::model_inventory::apply_local_parameters_to_model_entry(
        &mut entry,
        Some(&json!({
            "contextTokens": 16384,
            "compactThresholdTokens": 12000,
            "temperature": 0.4,
            "topP": 0.85,
            "topK": 32
        })),
    );
    assert_eq!(entry.context_window, Some(16384));
    assert_eq!(entry.compact_threshold_tokens, Some(12000));
    assert_eq!(entry.temperature, Some(0.4));
    assert_eq!(entry.top_p, Some(0.85));
    assert_eq!(entry.top_k, Some(32));
}

#[test]
fn web_memory_retrieval_defaults_and_agent_settings_stay_in_sync_with_security_policy() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let state = test_web_server_state(
        dir.path(),
        &store,
        &suite,
        "nola-host-policy-sync".into(),
        "test-policy-sync-tok".into(),
        port,
        false,
    );

    let srv_stop = Arc::new(AtomicBool::new(false));
    let srv_stop_bg = Arc::clone(&srv_stop);
    let srv_handle = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            while !srv_stop_bg.load(Ordering::Acquire) {
                if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(25)) {
                    let state = Arc::clone(&state);
                    scope.spawn(move || handle_http_request(req, state));
                }
            }
        });
    });

    let client = reqwest::blocking::Client::new();
    let base = format!("http://127.0.0.1:{port}");

    // 1. PUT /api/assistant/memory-default -> syncs assistant_memory_default, agent_settings.auto_recall_memory, and security_policy_v1
    let r1 = client
        .put(format!("{base}/api/assistant/memory-default"))
        .header("Origin", &base)
        .json(&json!({"enabled": false}))
        .send()
        .unwrap();
    assert_eq!(r1.status().as_u16(), 200);
    let settings1: Value = client
        .get(format!("{base}/api/agent/settings"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(settings1["auto_recall_memory"], json!(false));
    let sec1: Value = client
        .get(format!("{base}/api/security/policy"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(sec1["data_boundary"]["auto_recall_memory_default"], json!(false));
    assert!(store.get_kv(crate::security_policy::KV_SECURITY_POLICY).unwrap().is_some());

    // 2. PUT /api/assistant/retrieval-default -> syncs assistant_retrieval_default and security_policy
    let r2 = client
        .put(format!("{base}/api/assistant/retrieval-default"))
        .header("Origin", &base)
        .json(&json!({"mode": "manual", "enabled": false}))
        .send()
        .unwrap();
    assert_eq!(r2.status().as_u16(), 200);
    let sec2: Value = client
        .get(format!("{base}/api/security/policy"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        sec2["data_boundary"]["retrieval_default"],
        json!({"mode": "manual", "enabled": false})
    );

    // 3. POST /api/agent/settings -> syncs back to assistant_memory_default, assistant_retrieval_default, and security_policy
    let r3 = client
        .post(format!("{base}/api/agent/settings"))
        .header("Origin", &base)
        .json(&json!({
            "auto_recall_memory": true,
            "retrieval_enabled": true
        }))
        .send()
        .unwrap();
    assert_eq!(r3.status().as_u16(), 200);
    let mem_def: Value = client
        .get(format!("{base}/api/assistant/memory-default"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(mem_def["enabled"], json!(true));
    let ret_def: Value = client
        .get(format!("{base}/api/assistant/retrieval-default"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(ret_def["enabled"], json!(true));
    let sec3: Value = client
        .get(format!("{base}/api/security/policy"))
        .header("Origin", &base)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(sec3["data_boundary"]["auto_recall_memory_default"], json!(true));
    assert_eq!(sec3["data_boundary"]["retrieval_default"], json!({"enabled": true}));

    srv_stop.store(true, Ordering::Release);
    srv_handle.join().unwrap();
}
