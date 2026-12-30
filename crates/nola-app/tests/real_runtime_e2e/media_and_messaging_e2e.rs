// SPDX-License-Identifier: AGPL-3.0-only
//! Real-environment E2E tests for:
//! 1. HTTP Range (`206 Partial Content`, `416`, `HEAD`) video streaming on real `nola` server
//! 2. `generate_video` tool end-to-end (submit -> poll -> download -> atomic MP4 -> `ResourceEffect` + `chat.default_video_model` routing)
//! 3. Messaging channel native Markdown formatting & code-fence-aware chunking

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nola_tools::{ToolContext, ToolHandler};
use serde_json::{json, Value};

use crate::{free_local_port, repo_root, ChildGuard};

fn wait_for_health(base_url: &str, timeout: Duration) {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(resp) = client.get(format!("{base_url}/api/health")).send() {
            if resp.status().is_success() {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    panic!("nola server at {base_url} did not become healthy within {timeout:?}");
}

#[test]
fn real_e2e_video_artifact_http_range_streaming_and_head() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("range-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    // Create a realistic MP4 payload (valid ftyp header + 1024 deterministic bytes).
    let mut mp4_bytes = Vec::with_capacity(1024);
    mp4_bytes.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    for i in 0..(1024 - mp4_bytes.len()) {
        mp4_bytes.push((i % 251) as u8);
    }
    let video_path = ws_dir.join("clip_demo.mp4");
    std::fs::write(&video_path, &mp4_bytes).expect("write mp4 artifact");

    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let web_root = repo_root().join("apps/web");

    let child = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args([
            "web",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--web-root",
            web_root.to_str().unwrap(),
        ])
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_PROJECT_ROOT", &ws_dir)
        .env("NOLA_CLI_PROJECT_ROOT", &ws_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn nola web");
    let _guard = ChildGuard(child);
    wait_for_health(&base_url, Duration::from_secs(20));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    // Create a real conversation via HTTP API.
    let created: Value = client
        .post(format!("{base_url}/api/chat/conversations"))
        .header("Origin", &base_url)
        .json(&json!({
            "title": "Range Video E2E",
            "workspace_root": ws_dir.to_string_lossy()
        }))
        .send()
        .expect("create conversation")
        .error_for_status()
        .expect("create conversation status")
        .json()
        .expect("parse conversation");
    let conv_id = created["conversation"]["id"]
        .as_str()
        .or_else(|| created["id"].as_str())
        .expect("conversation id")
        .to_string();

    // Register the generated video artifact on the conversation via real SQLite store event.
    {
        let store = nola_store::Store::open(&db_path).expect("open store");
        let artifact_id = "video_art_001";
        store
            .append_event(
                &conv_id,
                "chat_assistant",
                json!({
                    "id": "msg_video_1",
                    "content": "Here is your video.",
                    "attachments": [{
                        "id": artifact_id,
                        "name": "clip_demo.mp4",
                        "path": video_path.to_string_lossy(),
                        "uri": format!("file://{}", video_path.to_string_lossy()),
                        "mime_type": "video/mp4",
                        "operation": "created"
                    }]
                }),
                1_700_000_000_000,
            )
            .expect("append assistant video event");
    }

    let url = format!("{base_url}/api/chat/conversations/{conv_id}/artifacts/video_art_001");

    // 1. HEAD probe: 200 OK, Accept-Ranges: bytes, Content-Type: video/mp4, Content-Length: 1024
    let head = client.head(&url).send().expect("HEAD video artifact");
    assert_eq!(head.status().as_u16(), 200, "HEAD must succeed");
    assert_eq!(
        head.headers().get("accept-ranges").and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(
        head.headers().get("content-type").and_then(|v| v.to_str().ok()),
        Some("video/mp4")
    );
    assert_eq!(
        head.headers().get("content-length").and_then(|v| v.to_str().ok()),
        Some("1024")
    );

    // 2. Partial Range bytes=0-23 -> 206 Partial Content
    let r1 = client
        .get(&url)
        .header("Range", "bytes=0-23")
        .send()
        .expect("GET range 0-23");
    assert_eq!(r1.status().as_u16(), 206, "must return 206 Partial Content");
    assert_eq!(
        r1.headers().get("content-range").and_then(|v| v.to_str().ok()),
        Some("bytes 0-23/1024")
    );
    let body1 = r1.bytes().expect("read range 1");
    assert_eq!(body1.as_ref(), &mp4_bytes[0..24]);

    // 3. Open-ended Range bytes=1000- -> 206 Partial Content (last 24 bytes)
    let r2 = client
        .get(&url)
        .header("Range", "bytes=1000-")
        .send()
        .expect("GET range 1000-");
    assert_eq!(r2.status().as_u16(), 206);
    assert_eq!(
        r2.headers().get("content-range").and_then(|v| v.to_str().ok()),
        Some("bytes 1000-1023/1024")
    );
    let body2 = r2.bytes().expect("read range 2");
    assert_eq!(body2.as_ref(), &mp4_bytes[1000..1024]);

    // 4. Out-of-bounds Range -> 416 Range Not Satisfiable
    let r3 = client
        .get(&url)
        .header("Range", "bytes=50000-60000")
        .send()
        .expect("GET range out of bounds");
    assert_eq!(r3.status().as_u16(), 416);
}

#[test]
fn real_e2e_video_generation_tool_submit_poll_download_and_routing() {
    // Allow loopback media download only inside this isolated local test process.
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("videogen-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    // Valid minimal MP4 header + body returned by real loopback Sora-protocol HTTP server.
    let mp4_payload: Vec<u8> = vec![
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1', 0x00, 0x00, 0x00, 0x08, b'm', b'd',
        b'a', b't',
    ];
    let payload_for_srv = mp4_payload.clone();
    let poll_count = Arc::new(AtomicUsize::new(0));
    let poll_count_srv = poll_count.clone();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback video API");
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        // Handle 3 sequential HTTP requests: POST /v1/videos, GET /v1/videos/vid_e2e_1, GET /v1/videos/vid_e2e_1/content
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.starts_with("POST /v1/videos") {
                let body = r#"{"id":"vid_e2e_1","status":"queued"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.starts_with("GET /v1/videos/vid_e2e_1/content") {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_for_srv.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&payload_for_srv);
                break;
            } else if first_line.starts_with("GET /v1/videos/vid_e2e_1") {
                let c = poll_count_srv.fetch_add(1, Ordering::SeqCst);
                let body = if c == 0 {
                    r#"{"id":"vid_e2e_1","status":"in_progress","progress":50}"#
                } else {
                    r#"{"id":"vid_e2e_1","status":"completed","progress":100}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let store = Arc::new(nola_store::Store::open(&db_path).expect("open store"));
    let cfg = json!({
        "llm": {
            "default_model": { "connection": "sora_local", "model": "sora-2" },
            "default_video_model": "sora_local:sora-2",
            "connections": [{
                "id": "sora_local",
                "protocol": "responses",
                "api_key": "sk-test-video-e2e",
                "endpoint": format!("http://127.0.0.1:{}/v1", addr.port()),
                "models": [{
                    "id": "sora-2",
                    "capabilities": { "video_generation": true }
                }]
            }]
        }
    });
    let parsed_cfg = nola_app::config::parse_applied_config_json(&cfg.to_string())
        .expect("parse applied config");
    nola_app::config::save_applied_config(&store, &parsed_cfg).expect("save config");

    let tool = nola_app::video_gen_tool::VideoGenerationTool::new(store.clone())
        .with_store_dir(tmp.path().to_path_buf());
    let ctx = ToolContext::new(ws_dir.clone()).with_session_id("conv-video-e2e");
    let result = tool.execute(
        &ctx,
        json!({
            "prompt": "A serene paper boat gliding down a sunlit mountain stream",
            "duration_seconds": 4,
            "aspect_ratio": "16:9",
            "output_path": "out/boat.mp4"
        }),
    );
    let payload_str = format!("{:?}", result.payload);
    assert!(!result.is_error, "generate_video returned error: {payload_str}");
    assert!(payload_str.len() < 4096, "result must stay well below 24 KiB spill budget");
    assert_eq!(result.effects.len(), 1);
    assert!(result.effects[0].uri.ends_with("boat.mp4"), "unexpected effect uri: {}", result.effects[0].uri);

    let saved_file = ws_dir.join("out/boat.mp4");
    assert!(saved_file.is_file(), "generated MP4 must exist at {saved_file:?}");
    let saved_bytes = std::fs::read(&saved_file).expect("read saved mp4");
    assert_eq!(saved_bytes, mp4_payload);

    let _ = handle.join();
}

#[test]
fn real_e2e_messaging_channel_markdown_chunking_and_media_formatting() {
    use nola_modules::messaging_format::{
        markdown_to_dingtalk, markdown_to_email_html, markdown_to_feishu_card_md,
        markdown_to_slack_mrkdwn, markdown_to_telegram_html, markdown_to_wechat_plain,
        markdown_to_whatsapp, split_markdown_chunks,
    };

    let sample = "# Daily Report\n\nHere is **bold**, *italic*, ~~old~~, `inline <code&tag>`, and [Nola](https://nola.ai).\n\n```rust\nfn main() {\n    println!(\"hello <world> & friends\");\n}\n```";

    let tg = markdown_to_telegram_html(sample);
    assert!(tg.contains("<b>Daily Report</b>"));
    assert!(tg.contains("<b>bold</b>"));
    assert!(tg.contains("<code>inline &lt;code&amp;tag&gt;</code>"));
    assert!(tg.contains("<a href=\"https://nola.ai\">Nola</a>"));
    assert!(tg.contains("<pre><code class=\"language-rust\">"));

    let slack = markdown_to_slack_mrkdwn(sample);
    assert!(slack.contains("*bold*"));
    assert!(slack.contains("<https://nola.ai|Nola>"));
    assert!(slack.contains("```"));

    let feishu = markdown_to_feishu_card_md(&format!("{sample}\n\n#### Subsection"));
    assert!(feishu.contains("# Daily Report"));
    assert!(feishu.contains("**Subsection**"));
    assert!(feishu.contains("[Nola](https://nola.ai)"));

    let wechat = markdown_to_wechat_plain(sample);
    assert!(!wechat.contains("**bold**"));
    assert!(wechat.contains("Nola (https://nola.ai)"));

    let wa = markdown_to_whatsapp(sample);
    assert!(wa.contains("*bold*"));

    let dt = markdown_to_dingtalk(sample);
    assert!(dt.1.contains("**bold**"));

    let email = markdown_to_email_html(sample);
    assert!(email.contains("<b>Daily Report</b>"));
    assert!(email.contains("<a href=\"https://nola.ai\">Nola</a>"));

    // Verify code-fence-aware chunking closes and re-opens fenced code blocks across chunks.
    let mut big_code = String::from("Intro\n\n```python\n");
    for i in 0..40 {
        big_code.push_str(&format!("print('line number {i:02} with extra padding text')\n"));
    }
    big_code.push_str("```\n\nConclusion.");
    let chunks = split_markdown_chunks(&big_code, 350);
    assert!(chunks.len() >= 3, "expected multiple chunks, got {}", chunks.len());
    for (idx, chunk) in chunks.iter().enumerate() {
        let fence_count = chunk.lines().filter(|l| l.trim_start().starts_with("```")).count();
        assert_eq!(
            fence_count % 2,
            0,
            "chunk {idx} has unbalanced code fences:\n{chunk}"
        );
    }

    // Verify binary_docs video sniffing distinguishes MP4 video from M4A audio.
    let mp4_hdr: &[u8] = &[0, 0, 0, 20, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0, 0, 0, 0];
    let m4a_hdr: &[u8] = &[0, 0, 0, 20, b'f', b't', b'y', b'p', b'M', b'4', b'A', b' ', 0, 0, 0, 0];
    assert_eq!(
        nola_tools::binary_docs::attachment_mime("clip.mp4", "application/octet-stream", mp4_hdr),
        "video/mp4"
    );
    assert_eq!(
        nola_tools::binary_docs::attachment_mime("voice.m4a", "application/octet-stream", m4a_hdr),
        "audio/mp4"
    );
}
