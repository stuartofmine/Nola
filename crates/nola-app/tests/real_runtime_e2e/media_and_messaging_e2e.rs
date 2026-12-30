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

    // Longer than what the server sends in one piece, as every real video is.
    const SIZE: usize = 100_000;
    let mut mp4_bytes = Vec::with_capacity(SIZE);
    mp4_bytes.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    for i in 0..(SIZE - mp4_bytes.len()) {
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

    let said = |answer: &reqwest::blocking::Response, name: &str| answer.headers().get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
    let head = client.head(&url).send().expect("HEAD video artifact");
    assert_eq!(head.status().as_u16(), 200, "HEAD must succeed");
    assert_eq!((said(&head, "accept-ranges"), said(&head, "content-type"), said(&head, "content-length")), ("bytes".into(), "video/mp4".into(), SIZE.to_string()));
    let whole = client.get(&url).send().expect("GET video artifact");
    assert_eq!((whole.status().as_u16(), said(&whole, "content-length")), (200, SIZE.to_string()));
    assert_eq!(whole.bytes().unwrap().as_ref(), &mp4_bytes[..]);

    // Every part comes with its length. Players seek by it, and Safari plays nothing without it.
    for (range, start, end) in [("bytes=0-23", 0, 23), ("bytes=1000-", 1000, SIZE - 1), ("bytes=0-99998", 0, SIZE - 2), ("bytes=-50000", 50_000, SIZE - 1), ("bytes=90000-999999", 90_000, SIZE - 1)] {
        let part = client.get(&url).header("Range", range).send().expect("GET a range");
        assert_eq!((part.status().as_u16(), said(&part, "content-range")), (206, format!("bytes {start}-{end}/{SIZE}")), "{range}");
        assert_eq!(said(&part, "content-length"), (end - start + 1).to_string(), "{range}");
        assert_eq!(part.bytes().unwrap().as_ref(), &mp4_bytes[start..=end], "{range}");
    }
    let beyond = client.get(&url).header("Range", "bytes=500000-600000").send().expect("GET range out of bounds");
    assert_eq!((beyond.status().as_u16(), said(&beyond, "content-range")), (416, format!("bytes */{SIZE}")));
    // What the server does not serve in parts comes as a whole.
    for range in ["bytes=abc", "bytes=0-1,5-6", "lines=1-2"] {
        let whole = client.get(&url).header("Range", range).send().expect("GET an unknown range");
        assert_eq!((whole.status().as_u16(), whole.bytes().unwrap().len()), (200, SIZE), "{range}");
    }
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
        markdown_to_whatsapp, split_markdown_bytes, split_markdown_chunks,
    };

    let sample = "# Daily **Report**\n\nHere is **bold *and* more**, *italic*, ~~old~~, `inline <code&tag>`, 2 * 3 * 4, and [Nola](https://nola.ai?a=1&b=2).\n\n> one\n> two\n\n- a\n  - b\n\n```rust\nfn main() {\n    println!(\"hello <world> & friends\");\n}\n```\n\n![clip](/home/me/clip.mp4) <!channel>";
    let code = "fn main() {\n    println!(&quot;hello &lt;world&gt; &amp; friends&quot;);\n}";
    assert_eq!(markdown_to_telegram_html(sample), format!("<b>Daily Report</b>\n\nHere is <b>bold <i>and</i> more</b>, <i>italic</i>, <s>old</s>, <code>inline &lt;code&amp;tag&gt;</code>, 2 * 3 * 4, and <a href=\"https://nola.ai?a=1&amp;b=2\">Nola</a>.\n\n<blockquote>one\ntwo</blockquote>\n\n• a\n  • b\n\n<pre><code class=\"language-rust\">{code}</code></pre>\n\nclip &lt;!channel&gt;"));
    // Slack reads `<!channel>` as a call to everybody, so nothing of a reply may look like one.
    assert_eq!(markdown_to_slack_mrkdwn(sample), "*Daily Report*\n\nHere is *bold _and_ more*, _italic_, ~old~, `inline &lt;code&amp;tag&gt;`, 2 * 3 * 4, and <https://nola.ai?a=1&amp;b=2|Nola>.\n\n> one\n> two\n\n• a\n  • b\n\n```\nfn main() {\n    println!(\"hello &lt;world&gt; &amp; friends\");\n}\n```\n\nclip &lt;!channel&gt;");
    let whatsapp = markdown_to_whatsapp(sample);
    assert!(whatsapp.starts_with("*Daily Report*\n\nHere is *bold _and_ more*, _italic_, ~old~,") && whatsapp.contains("Nola (https://nola.ai?a=1&b=2)"), "{whatsapp}");
    let wechat = markdown_to_wechat_plain(sample);
    assert!(wechat.starts_with("【Daily Report】\n\nHere is bold and more, italic, old,") && wechat.contains("[rust]\n  fn main() {\n      println!"), "{wechat}");

    let feishu = markdown_to_feishu_card_md(&format!("{sample}\n\n#### Subsection\n\n```\n#### no heading\n```"));
    assert!(feishu.contains("# Daily **Report**") && feishu.contains("\n**Subsection**") && feishu.contains("\n#### no heading"), "{feishu}");
    let dingtalk = markdown_to_dingtalk(sample);
    assert_eq!((dingtalk.0.as_str(), dingtalk.1.as_str()), ("Daily Report", sample));
    // The lines of a code block are not broken a second time in a mail.
    let email = markdown_to_email_html(sample);
    assert!(email.contains("<b>Daily Report</b><br/>") && email.contains(code), "{email}");

    // Verify code-fence-aware chunking closes and re-opens fenced code blocks across chunks.
    let mut big_code = String::from("Intro\n\n```python\n");
    for i in 0..40 {
        big_code.push_str(&format!("print('line number {i:02} with extra padding text')\n"));
    }
    big_code.push_str("```\n\nConclusion.");
    let long_line = format!("{big_code}\n\n{}", "一段没有换行的长中文，".repeat(200));
    let cuts: [(Vec<String>, fn(&str) -> usize, usize); 2] =
        [(split_markdown_chunks(&long_line, 350), |text| text.chars().count(), 350), (split_markdown_bytes(&long_line, 1000), str::len, 1000)];
    for (chunks, size, limit) in cuts {
        for (idx, chunk) in chunks.iter().enumerate() {
            assert!(size(chunk) <= limit, "chunk {idx} is too long:\n{chunk}");
            let fence_count = chunk.lines().filter(|l| l.trim_start().starts_with("```")).count();
            assert_eq!(fence_count % 2, 0, "chunk {idx} has unbalanced code fences:\n{chunk}");
            assert!(!chunk.contains("```python\n```"), "chunk {idx} has an empty code block:\n{chunk}");
        }
        let all = chunks.join("\n");
        assert_eq!(all.matches("print('line number").count(), 40);
        assert_eq!(all.matches("一段没有换行的长中文，").count(), 200);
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
