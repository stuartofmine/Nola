// SPDX-License-Identifier: AGPL-3.0-only
//! Real-environment E2E tests for:
//! 1. HTTP Range (`206 Partial Content`, `416`, `HEAD`) video streaming on real `nola` server
//! 2. Videos and pictures from every provider: request, lost answers, download, saved file, and the models that the settings offer
//! 3. Messaging channel native Markdown formatting & code-fence-aware chunking

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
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

/// One server that speaks as every maker of videos does, and one elsewhere that keeps a finished file.
#[test]
fn real_e2e_videos_of_every_provider_are_made_and_saved() {
    use nola_app::{media_generation::MediaGenerationTool, model_catalog::MediaKind};
    const MP4: &[u8] = b"\0\0\0\x18ftypisom\0\0\x02\0isommp41\0\0\0\x08mdat";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    type Log = Arc<Mutex<Vec<(String, String, Value)>>>;
    fn serve(log: Log, answer: impl Fn(&str, usize) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> + Send + 'static) -> u16 {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || for mut request in server.incoming_requests() {
            let key = request.headers().iter().find(|h| h.field.equiv("Authorization") || h.field.equiv("x-goog-api-key")).map(|h| h.value.to_string()).unwrap_or_default();
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().to_owned();
            let seen = { let mut log = log.lock().unwrap(); log.push((path.clone(), key, serde_json::from_str(&body).unwrap_or_default())); log.iter().filter(|(other, ..)| *other == path).count() };
            let _ = request.respond(answer(&path, seen));
        });
        port
    }
    let json_of = |value: Value| tiny_http::Response::from_string(value.to_string());
    let (elsewhere, provider): (Log, Log) = Default::default();
    let storage = serve(elsewhere.clone(), |_, _| tiny_http::Response::from_data(MP4));
    let port = serve(provider.clone(), move |path, seen| match path {
        "/v1/videos" => json_of(json!({ "id": "one", "status": "queued" })),
        // An answer that is lost on the way does not end a job that is paid for.
        "/v1/videos/one" if seen == 1 => json_of(json!({ "error": { "message": "overloaded" } })).with_status_code(503),
        "/v1/videos/one" => json_of(json!({ "id": "one", "status": if seen == 2 { "in_progress" } else { "completed" }, "seconds": "8" })),
        "/v1/videos/one/content" => tiny_http::Response::from_string("").with_status_code(302)
            .with_header(tiny_http::Header::from_bytes("Location", format!("http://127.0.0.1:{storage}/one.mp4")).unwrap()),
        "/api/v3/contents/generations/tasks" => json_of(json!({ "id": "two" })),
        "/api/v3/contents/generations/tasks/two" => json_of(json!({ "id": "two", "status": "succeeded", "content": { "video_url": format!("http://127.0.0.1:{storage}/two.mp4") }, "duration": 5 })),
        "/api/v1/services/aigc/video-generation/video-synthesis" => json_of(json!({ "output": { "task_id": "three", "task_status": "PENDING" } })),
        "/api/v1/tasks/three" => json_of(json!({ "output": { "task_id": "three", "task_status": "SUCCEEDED", "video_url": format!("http://127.0.0.1:{storage}/three.mp4") } })),
        "/v1beta/interactions" => json_of(json!({ "id": "v1_four", "status": "completed", "steps": [
            { "type": "user_input", "content": [{ "type": "text", "text": "x" }] },
            { "type": "model_output", "content": [{ "type": "video", "mime_type": "video/mp4", "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, MP4) }] },
        ] })),
        "/v1/images/generations" => json_of(json!({ "data": [{ "b64_json": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, PNG) }] })),
        _ => json_of(json!({ "error": { "message": format!("no {path}") } })).with_status_code(404),
    });

    let tmp = tempfile::tempdir().unwrap();
    let (db_path, ws) = (tmp.path().join("media.db"), tmp.path().join("workspace"));
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("first.png"), PNG).unwrap();
    std::fs::write(ws.join("last.png"), PNG).unwrap();
    std::fs::write(ws.join("notes.txt"), "no picture").unwrap();
    let store = Arc::new(nola_store::Store::open(&db_path).unwrap());
    let connection = |id: &str, protocol: &str, path: &str, models: &[&str]| json!({
        "id": id, "protocol": protocol, "api_key": format!("key-{id}"), "endpoint": format!("http://127.0.0.1:{port}{path}"),
        "models": models.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>(),
    });
    let save = |choice: Option<&str>| {
        let config = json!({ "llm": {
            "default_model": { "connection": "gateway", "model": "gpt-5" }, "default_video_model": choice,
            "connections": [
                connection("gateway", "responses", "/v1", &["gpt-5", "gpt-image-2", "sora-2"]),
                connection("ark", "chat_completions", "/api/v3", &["doubao-seedance-2-0-260128"]),
                connection("ali", "chat_completions", "/compatible-mode/v1", &["wan2.7-i2v", "wan2.6-t2v", "wan2.7-t2i"]),
                connection("google", "gemini", "/v1beta", &["gemini-omni-1.2-flash", "imagen-4.0-generate-001"]),
            ],
        } });
        nola_app::config::save_applied_config(&store, &nola_app::config::parse_applied_config_json(&config.to_string()).unwrap()).unwrap();
    };
    save(None);
    let video = MediaGenerationTool::new(MediaKind::Video, store.clone(), None);
    let ctx = ToolContext::new(ws.clone()).with_session_id("conv-media-e2e");
    let make = |args: Value| {
        let result = video.execute(&ctx, args);
        assert!(!result.is_error, "{:?}", result.payload);
        assert_eq!(result.effects.len(), 1);
        let made = result.payload.to_model_value()["videos"][0].clone();
        assert_eq!((std::fs::read(made["path"].as_str().unwrap()).unwrap().as_slice(), &made["mime_type"]), (MP4, &json!("video/mp4")));
        made
    };
    let sent = |path: &str| provider.lock().unwrap().iter().rev().find(|(other, ..)| other == path).cloned().unwrap();

    // Without a choice the first model that can is taken. The key stays with the provider.
    let made = make(json!({ "prompt": "A paper boat", "duration_seconds": 8, "aspect_ratio": "9:16", "output_path": "out/boat" }));
    assert!(made["path"].as_str().unwrap().ends_with("out/boat.mp4") && made["duration_seconds"] == 8.0, "{made}");
    let (_, key, body) = sent("/v1/videos");
    assert_eq!((key.as_str(), body), ("Bearer key-gateway", json!({ "model": "sora-2", "prompt": "A paper boat", "seconds": "8", "size": "720x1280" })));
    assert_eq!(elsewhere.lock().unwrap().as_slice(), [("/one.mp4".to_owned(), String::new(), Value::Null)]);

    make(json!({ "prompt": "A cat", "model": "ark:doubao-seedance-2-0-260128", "duration_seconds": 5, "aspect_ratio": "16:9", "resolution": "720p", "audio": false, "reference_image_path": "first.png" }));
    let body = sent("/api/v3/contents/generations/tasks").2;
    assert_eq!(body.as_object().unwrap().iter().filter(|(name, _)| *name != "content").map(|(name, value)| format!("{name}={value}")).collect::<std::collections::BTreeSet<_>>(),
        ["model=\"doubao-seedance-2-0-260128\"", "ratio=\"16:9\"", "resolution=\"720p\"", "duration=5", "generate_audio=false"].map(str::to_owned).into());
    assert_eq!((&body["content"][0], &body["content"][1]["role"]), (&json!({ "type": "text", "text": "A cat" }), &json!("first_frame")));

    make(json!({ "prompt": "A dog", "model": "wan2.7-i2v", "resolution": "1280x720", "aspect_ratio": "16:9", "reference_image_path": "first.png", "last_frame_path": "last.png" }));
    let body = sent("/api/v1/services/aigc/video-generation/video-synthesis").2;
    assert_eq!((body["input"]["media"].as_array().unwrap().iter().map(|part| part["type"].as_str().unwrap()).collect::<Vec<_>>(), &body["parameters"]), (vec!["first_frame", "last_frame"], &json!({ "resolution": "720P" })));
    make(json!({ "prompt": "A dog", "model": "wan2.6-t2v", "aspect_ratio": "1:1" }));
    assert_eq!(sent("/api/v1/services/aigc/video-generation/video-synthesis").2["parameters"], json!({ "size": "960*960" }));

    make(json!({ "prompt": "A marble", "model": "google:gemini-omni-1.2-flash", "duration_seconds": 30, "resolution": "720p", "reference_image_path": "first.png" }));
    let (_, key, body) = sent("/v1beta/interactions");
    assert_eq!((key.as_str(), &body["response_format"]), ("key-google", &json!({ "type": "video", "duration": "15s", "resolution": "720p" })));
    assert_eq!((&body["input"][0]["mime_type"], &body["input"][1]), (&json!("image/png"), &json!({ "type": "text", "text": "A marble" })));

    let picture = MediaGenerationTool::new(MediaKind::Image, store.clone(), None).execute(&ctx, json!({ "prompt": "A cup", "n": 1 }));
    assert_eq!((picture.is_error, &picture.payload.to_model_value()["images"][0]["mime_type"]), (false, &json!("image/png")), "{:?}", picture.payload);
    for (args, reason) in [
        (json!({ "prompt": "x", "model": "veo-3" }), "Connected: gateway:sora-2, ark:doubao-seedance-2-0-260128"),
        (json!({ "prompt": "x", "reference_image_path": "../secret.png" }), "outside the workspace"),
        (json!({ "prompt": "x", "reference_image_path": "notes.txt" }), "no PNG"),
        (json!({ "prompt": "x", "output_path": "../out.mp4" }), "outside the workspace"),
    ] {
        let refused = video.execute(&ctx, args);
        assert!(refused.is_error && refused.payload.to_model_value().to_string().contains(reason), "{reason}: {:?}", refused.payload);
    }
    // Somebody who stops does not wait for the provider.
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut stopped = ToolContext::new(ws.clone());
    stopped.cancel = Some(cancel);
    assert!(video.execute(&stopped, json!({ "prompt": "x" })).is_error);

    // The settings offer the models that can, and say what happens without a choice.
    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    save(Some("ark:doubao-seedance-2-0-260128"));
    let child = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["web", "--host", "127.0.0.1", "--port", &port.to_string(), "--web-root", repo_root().join("apps/web").to_str().unwrap()])
        .env("NOLA_DB_PATH", &db_path).env("NOLA_PROJECT_ROOT", &ws).env("NOLA_CLI_PROJECT_ROOT", &ws)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn nola web");
    let _guard = ChildGuard(child);
    wait_for_health(&base_url, Duration::from_secs(20));
    let settings = || reqwest::blocking::Client::new().get(format!("{base_url}/api/models/config")).header("Accept-Language", "zh-CN").send().unwrap().json::<Value>().unwrap()["llm"].clone();
    let offered = || settings()["media_models"].clone();
    let values = |offer: &Value| offer["options"].as_array().unwrap().iter().map(|option| option["value"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let offer = offered();
    assert_eq!(values(&offer["image"]), ["", "gateway:gpt-image-2", "ali:wan2.7-t2i", "google:imagen-4.0-generate-001"]);
    assert_eq!(values(&offer["video"]), ["", "gateway:sora-2", "ark:doubao-seedance-2-0-260128", "ali:wan2.7-i2v", "ali:wan2.6-t2v", "google:gemini-omni-1.2-flash"]);
    assert_eq!((&offer["image"]["selected"], &offer["video"]["selected"]), (&json!(""), &json!("ark:doubao-seedance-2-0-260128")));
    assert_eq!(offer["image"]["options"][0]["label"], "自动（gpt-image-2 · gateway）");
    save(Some("gone:some-model"));
    let offer = offered();
    assert_eq!((&offer["video"]["selected"], offer["video"]["options"].as_array().unwrap().last().unwrap()), (&json!("gone:some-model"), &json!({ "value": "gone:some-model", "label": "gone:some-model（不可用）" })));
    assert_eq!(settings()["missing_routing_slots"], json!(["default_video_model"]));

    // The apps ask the same question by command, and store a choice as a setting.
    let suite = nola_modules::ModulesSuite::new((*store).clone(), ws, None);
    let command = |name: &str, args: Value| nola_app::daemon::dispatch_command(&store, &suite, name, &args).unwrap();
    command("put_product_setting", json!({ "key": "chat.default_video_model", "value_json": json!({ "default_video_model": "google:gemini-omni-1.2-flash" }).to_string(), "updated_at_ms": 1 }));
    let answer = command("media_model_choices", json!({ "locale": "zh-CN" }));
    assert_eq!((&answer, &answer["video"]["selected"]), (&offered(), &json!("google:gemini-omni-1.2-flash")));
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

/// A video goes to a model that can watch it. Any other model gets the file's place and answers all the same.
#[test]
fn real_e2e_a_video_reaches_the_model_in_a_form_it_can_take() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let repo = home.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let asked: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.server_addr());
    let log = asked.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let answer = if request.url().starts_with("/v1beta") {
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"I saw it\"}]},\"finishReason\":\"STOP\"}]}\n\n"
        } else { "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"here it is\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n" };
        log.lock().unwrap().push((request.url().to_owned(), body));
        let _ = request.respond(tiny_http::Response::from_string(answer).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    let (_web, http, base) = super::isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let post = |path: &str, body: Value| {
        let res = http.post(format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
        assert!(res.status().is_success(), "{path}: {}", res.status());
        res.text().unwrap()
    };
    let video = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"\0\0\0\x18ftypisom\0\0\x02\0isommp41\0\0\0\x08mdat");
    let ask = |connection: Value, answer: &str| {
        post("/api/models/config", connection);
        let made: Value = serde_json::from_str(&post("/api/chat/conversations", json!({ "title": "Video", "workspace_root": repo }))).unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        asked.lock().unwrap().clear();
        for content in ["What happens in this video?", "And then?"] {
            let first = content.starts_with("What");
            let attachments = if first { json!([{ "name": "clip.mp4", "mimeType": "video/mp4", "dataBase64": video }]) } else { json!([]) };
            let events = post(&format!("/api/chat/conversations/{id}/messages"), json!({ "content": content, "expert_dispatch": "main_agent", "attachments": attachments }));
            assert!(events.contains(answer) && !events.contains("\"type\":\"error\""), "{events}");
        }
        let bodies = asked.lock().unwrap().iter().filter(|(_, body)| body.contains("in this video?")).map(|(_, body)| body.clone()).collect::<Vec<_>>();
        assert!(bodies.len() >= 2);
        bodies
    };
    for body in ask(json!({ "connection_id": "m", "endpoint": format!("{origin}/v1"), "protocol": "chat_completions", "model": "scripted", "api_key": "x" }), "here it is") {
        assert!(!body.contains(&video));
        let at = body.find(".nola-staged-attachments/").expect("the place of the file");
        let place: String = body[at..].chars().take_while(|c| !matches!(c, '\\' | '"' | '\n')).collect();
        assert!(repo.join(&place).is_file(), "{place}");
    }
    let bodies = ask(json!({ "connection_id": "g", "endpoint": format!("{origin}/v1beta"), "protocol": "gemini", "model": "gemini-scripted", "api_key": "x" }), "I saw it");
    assert!(bodies[0].contains(&video) && bodies[0].contains("video/mp4"), "{}", bodies[0]);
}
