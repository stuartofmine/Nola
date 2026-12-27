// SPDX-License-Identifier: AGPL-3.0-only
//! Sustained multi-cycle Codex-grade real Chrome CDP debugging end-to-end test.
//!
//! Launches a real local HTTP server serving a multi-page intentionally buggy SPA
//! and drives real headless Chrome through `BrowserTool::execute` across 2 full
//! start -> debug -> stop cycles covering all 12 browser debugging capabilities.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use nola_tools::browser::BrowserTool;
use nola_tools::{ToolContext, ToolHandler};
use serde_json::{json, Value};

struct LocalSpaServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LocalSpaServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test HTTP server");
        let port = listener.local_addr().expect("local_addr").port();
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking on listener");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);

        let handle = thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread::spawn(move || handle_http_conn(stream));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            shutdown,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for LocalSpaServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_http_conn(mut stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");

    let (status, content_type, body) = match path {
        "/" => ("200 OK", "text/html; charset=utf-8", MAIN_PAGE_HTML),
        "/iframe" => ("200 OK", "text/html; charset=utf-8", IFRAME_PAGE_HTML),
        "/api/ok" => ("200 OK", "application/json", r#"{"ok":true}"#),
        "/api/fail" => (
            "500 Internal Server Error",
            "application/json",
            r#"{"code":"E_BOOM","detail":"db timeout"}"#,
        ),
        "/page2" => ("200 OK", "text/html; charset=utf-8", PAGE2_HTML),
        "/favicon.ico" => ("204 No Content", "image/x-icon", ""),
        _ => ("404 Not Found", "text/plain; charset=utf-8", "not found"),
    };

    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

const MAIN_PAGE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Nola Codex CDP Debug SPA</title>
  <style>
    body {
      margin: 0;
      padding: 20px;
      font-family: system-ui, sans-serif;
    }
    #theme-box {
      width: 220px;
      height: 80px;
      background-color: rgb(240, 240, 240);
      border: 2px solid #333;
      margin: 12px 0;
      padding: 8px;
    }
    @media (prefers-color-scheme: dark) {
      #theme-box {
        background-color: rgb(17, 17, 17);
        color: #fff;
      }
    }
    #subframe {
      display: block;
      margin-top: 32px;
      margin-left: 48px;
      width: 260px;
      height: 90px;
      border: 2px solid #0a66c2;
    }
    #tall-spacer {
      height: 2400px;
      background: linear-gradient(180deg, #eef2ff 0%, #c7d2fe 100%);
      margin-top: 24px;
      padding: 16px;
    }
  </style>
</head>
<body>
  <h1>Nola Codex CDP Debug SPA</h1>
  <div id="theme-box" class="theme-card" data-role="theme-probe">Theme Probe Box</div>

  <div>
    <input id="text-input" type="text" placeholder="Type here" />
    <button id="err-btn" type="button">Trigger Errors</button>
    <button id="net-btn" type="button">Trigger Network</button>
  </div>

  <iframe id="subframe" src="/iframe"></iframe>

  <div id="tall-spacer">Tall content for full_page screenshot</div>

  <script>
    window.__iframeClicked = false;
    window.__keys = [];

    localStorage.setItem("nola_ls", "ls_val");
    sessionStorage.setItem("nola_ss", "ss_val");
    document.cookie = "nola_ck=ck_val; path=/";

    const inputEl = document.getElementById("text-input");
    inputEl.addEventListener("keydown", (e) => {
      window.__keys.push(e.key);
    });

    document.getElementById("err-btn").addEventListener("click", () => {
      console.log("hello");
      console.warn("careful");
      console.error("broken");
      setTimeout(() => {
        throw new Error("uncaught_codex_boom");
      }, 10);
    });

    document.getElementById("net-btn").addEventListener("click", () => {
      fetch("/api/ok").then((r) => r.text()).catch(() => {});
      fetch("/api/fail").then((r) => r.text()).catch(() => {});
      fetch("http://127.0.0.1:1/dead").catch(() => {});
    });
  </script>
</body>
</html>
"#;

const IFRAME_PAGE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Subframe</title>
  <style>
    body { margin: 12px; }
    #iframe-btn { padding: 8px 16px; font-size: 14px; }
  </style>
</head>
<body>
  <button id="iframe-btn" onclick="window.parent.__iframeClicked = true">Inside Iframe</button>
</body>
</html>
"#;

const PAGE2_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Nola Page Two</title>
</head>
<body>
  <h1 id="page2-heading">Welcome to Page 2</h1>
</body>
</html>
"#;

fn count_leaked_shot_files() -> usize {
    std::fs::read_dir(std::env::temp_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.starts_with("nola-browser-shot-") && n.ends_with(".png"))
                })
                .count()
        })
        .unwrap_or(0)
}

fn assert_valid_png_attachment(res: &nola_types::ToolExecutionResult, label: &str) -> (u32, u32) {
    assert!(
        !res.is_error,
        "{label}: screenshot returned error: {:?}",
        res.payload.to_model_value()
    );
    assert_eq!(
        res.media.len(),
        1,
        "{label}: expected 1 PNG media attachment, got {}",
        res.media.len()
    );
    let att = &res.media[0];
    assert_eq!(att.mime_type, "image/png", "{label}: expected image/png");
    let bytes = B64
        .decode(&att.bytes_base64)
        .expect("decode screenshot base64");
    assert_eq!(bytes.len(), att.raw_bytes_len, "{label}: raw_bytes_len mismatch");
    assert!(
        bytes.len() > 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n",
        "{label}: invalid PNG magic header (len={})",
        bytes.len()
    );
    let img = image::load_from_memory(&bytes).expect("decode PNG image");
    (img.width(), img.height())
}

fn exec_ok(tool: &BrowserTool, ctx: &ToolContext, args: Value, step: &str) -> Value {
    let res = tool.execute(ctx, args);
    let val = res.payload.to_model_value();
    assert!(
        !res.is_error,
        "{step} failed unexpectedly: {}",
        serde_json::to_string_pretty(&val).unwrap_or_default()
    );
    val
}

#[test]
fn real_chrome_codex_debugging_two_full_cycles() {
    let server = LocalSpaServer::start();
    let base_url = server.base_url();
    let tmp_workspace = tempfile::tempdir().expect("temp workspace");
    let ctx = ToolContext::new(tmp_workspace.path());
    let tool = BrowserTool;

    let shots_before = count_leaked_shot_files();

    for cycle in 1..=2 {
        eprintln!("=== Cycle {cycle}/2 against {base_url} ===");

        // 1. start (headless: true)
        let started = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "start", "headless": true }),
            &format!("cycle {cycle} step 1: start"),
        );
        assert_eq!(started["running"], true, "cycle {cycle}: browser not running");

        // 2. navigate to unreachable http://127.0.0.1:1/ -> assert explicit errorText failure
        let bad_nav = tool.execute(
            &ctx,
            json!({ "action": "navigate", "url": "http://127.0.0.1:1/", "timeout_ms": 5000 }),
        );
        let bad_val = bad_nav.payload.to_model_value();
        assert!(
            bad_nav.is_error,
            "cycle {cycle} step 2: navigating to unreachable http://127.0.0.1:1/ MUST fail, got ok: {bad_val}"
        );
        let bad_str = bad_val.to_string();
        assert!(
            bad_str.contains("ERR_") || bad_str.contains("navigate failed"),
            "cycle {cycle} step 2: expected explicit CDP errorText in failure, got: {bad_str}"
        );

        // 3. navigate to http://127.0.0.1:<port>/ -> assert ok: true
        let nav_ok = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "navigate", "url": format!("{base_url}/") }),
            &format!("cycle {cycle} step 3: navigate /"),
        );
        assert_eq!(nav_ok["ok"], true);
        assert_eq!(nav_ok["title"], "Nola Codex CDP Debug SPA");

        // 4. snapshot -> find #iframe-btn ref inside same-origin iframe -> click by ref -> eval
        let snap = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "snapshot" }),
            &format!("cycle {cycle} step 4: snapshot"),
        );
        let elements = snap["elements"]
            .as_array()
            .expect("snapshot elements array");
        let iframe_btn = elements
            .iter()
            .find(|el| el.get("id").and_then(|v| v.as_str()) == Some("iframe-btn"))
            .unwrap_or_else(|| {
                panic!(
                    "cycle {cycle} step 4: #iframe-btn not found in snapshot elements: {}",
                    serde_json::to_string_pretty(&elements).unwrap_or_default()
                )
            });
        let iframe_ref = iframe_btn["ref"]
            .as_str()
            .expect("#iframe-btn missing ref")
            .to_string();
        assert_eq!(
            iframe_btn.get("frame").and_then(|v| v.as_str()),
            Some("subframe"),
            "cycle {cycle} step 4: expected frame='subframe'"
        );

        let click_iframe = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "click", "ref": iframe_ref }),
            &format!("cycle {cycle} step 4: click #iframe-btn by ref"),
        );
        assert_eq!(click_iframe["ok"], true);

        let iframe_clicked = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "eval", "expression": "window.__iframeClicked === true" }),
            &format!("cycle {cycle} step 4: eval window.__iframeClicked"),
        );
        assert_eq!(
            iframe_clicked["value"], true,
            "cycle {cycle} step 4: clicking #iframe-btn by ref did not trigger iframe button click!"
        );

        // A re-render must never retarget a previously observed element.
        let field_ref = elements.iter().find(|el| el["id"] == "text-input").unwrap()["ref"].clone();
        let js = |expression: &str| exec_ok(&tool, &ctx, json!({"action":"eval", "expression":expression}), "edit SPA");
        js(r#"document.body.insertAdjacentHTML("afterbegin", '<input id="trap" type="password" value="never-echo-this">')"#);
        let updated = exec_ok(&tool, &ctx, json!({"action":"snapshot"}), "reindex");
        assert!(!updated.to_string().contains("never-echo-this"));
        assert!(updated["elements"].as_array().unwrap().iter().any(|el| el["id"] == "text-input" && el["ref"] == field_ref));
        js("document.querySelector('#text-input').onclick = () => document.querySelector('#trap').focus(); true");
        let redirected = tool.execute(&ctx, json!({"action":"type_text", "ref":field_ref, "text":"wrong target"}));
        assert!(redirected.is_error, "{:?}", redirected.payload);
        assert_eq!(js("document.querySelector('#trap').value")["value"], "never-echo-this");
        js("document.querySelector('#text-input').onclick = null; document.querySelector('#trap').remove(); true");
        let stale = updated["elements"].as_array().unwrap().iter().find(|el| el["id"] == "trap").unwrap()["ref"].clone();
        assert!(tool.execute(&ctx, json!({"action":"click", "ref":stale, "selector":"#text-input"})).is_error);
        js("document.querySelector('#text-input').value = 'old'; true");
        exec_ok(&tool, &ctx, json!({"action":"type_text","ref":field_ref,"clear":true,"text":"新内容"}), "replace");
        assert_eq!(js("document.querySelector('#text-input').value")["value"], "新内容");
        js("document.querySelector('#text-input').value = ''; true");

        // 5. click #text-input -> type_text "hello world" -> press_key Enter, Backspace, Tab
        exec_ok(
            &tool,
            &ctx,
            json!({ "action": "click", "selector": "#text-input" }),
            &format!("cycle {cycle} step 5: click #text-input"),
        );
        exec_ok(
            &tool,
            &ctx,
            json!({ "action": "type_text", "text": "hello world" }),
            &format!("cycle {cycle} step 5: type_text"),
        );
        for key in ["Enter", "Backspace", "Tab"] {
            exec_ok(
                &tool,
                &ctx,
                json!({ "action": "press_key", "key": key }),
                &format!("cycle {cycle} step 5: press_key {key}"),
            );
        }
        let input_and_keys = exec_ok(
            &tool,
            &ctx,
            json!({
                "action": "eval",
                "expression": "({ value: document.getElementById('text-input').value, keys: window.__keys })"
            }),
            &format!("cycle {cycle} step 5: verify input & keys"),
        );
        assert_eq!(
            input_and_keys["value"]["value"], "hello worl",
            "cycle {cycle} step 5: expected 'hello world' minus 1 Backspace = 'hello worl', got: {input_and_keys}"
        );
        let keys: Vec<&str> = input_and_keys["value"]["keys"]
            .as_array()
            .expect("window.__keys array")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(
            keys,
            vec!["Enter", "Backspace", "Tab"],
            "cycle {cycle} step 5: expected real keydown events for Enter, Backspace, Tab"
        );

        // 6. click #err-btn -> wait 150ms -> console_logs(level="exception") -> console_logs(level="error", clear=true) -> console_logs()
        exec_ok(
            &tool,
            &ctx,
            json!({ "action": "click", "selector": "#err-btn" }),
            &format!("cycle {cycle} step 6: click #err-btn"),
        );
        thread::sleep(Duration::from_millis(150));

        let exc_logs = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "console_logs", "level": "exception", "duration_ms": 200 }),
            &format!("cycle {cycle} step 6: console_logs exception"),
        );
        let exc_arr = exc_logs["logs"].as_array().expect("exception logs array");
        assert!(
            exc_arr.iter().any(|entry| {
                let txt = entry.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let desc = entry
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                txt.contains("uncaught_codex_boom") || desc.contains("uncaught_codex_boom")
            }),
            "cycle {cycle} step 6: expected 'uncaught_codex_boom' in exception logs, got: {exc_logs}"
        );

        let err_logs = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "console_logs", "level": "error", "clear": true, "duration_ms": 50 }),
            &format!("cycle {cycle} step 6: console_logs error + clear"),
        );
        let err_arr = err_logs["logs"].as_array().expect("error logs array");
        assert!(
            err_arr.iter().any(|entry| {
                entry
                    .get("text")
                    .and_then(|v| v.as_str())
                    .is_some_and(|t| t.contains("broken"))
            }),
            "cycle {cycle} step 6: expected 'broken' in error logs, got: {err_logs}"
        );

        let cleared_logs = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "console_logs", "duration_ms": 50 }),
            &format!("cycle {cycle} step 6: console_logs after clear"),
        );
        assert_eq!(
            cleared_logs["count"], 0,
            "cycle {cycle} step 6: expected cleared console buffer, got: {cleared_logs}"
        );

        // 7. click #net-btn -> wait_for(network_idle=true) -> network_events(failed_only=true) -> network_body
        exec_ok(
            &tool,
            &ctx,
            json!({ "action": "click", "selector": "#net-btn" }),
            &format!("cycle {cycle} step 7: click #net-btn"),
        );
        let idle_res = tool.execute(
            &ctx,
            json!({ "action": "wait_for", "network_idle": true, "timeout_ms": 8000 }),
        );
        let idle = idle_res.payload.to_model_value();
        if idle_res.is_error || idle["matched"] != true {
            let all_net = tool
                .execute(&ctx, json!({ "action": "network_events", "duration_ms": 50 }))
                .payload
                .to_model_value();
            panic!(
                "cycle {cycle} step 7: network_idle not reached: {idle}\nall network_events: {}",
                serde_json::to_string_pretty(&all_net).unwrap_or_default()
            );
        }

        let failed_net = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "network_events", "failed_only": true, "duration_ms": 150 }),
            &format!("cycle {cycle} step 7: network_events failed_only"),
        );
        let failed_events = failed_net["events"]
            .as_array()
            .expect("failed network events array");

        let fail_500 = failed_events
            .iter()
            .find(|ev| {
                ev.get("url")
                    .and_then(|v| v.as_str())
                    .is_some_and(|u| u.ends_with("/api/fail"))
                    && ev.get("status").and_then(|v| v.as_u64()) == Some(500)
            })
            .unwrap_or_else(|| {
                panic!(
                    "cycle {cycle} step 7: missing 500 /api/fail event in failed_events: {}",
                    serde_json::to_string_pretty(&failed_events).unwrap_or_default()
                )
            });
        let dead_req = failed_events.iter().find(|ev| {
            ev.get("url")
                .and_then(|v| v.as_str())
                .is_some_and(|u| u.contains("127.0.0.1:1/dead"))
                && ev.get("failed").and_then(|v| v.as_bool()) == Some(true)
        });
        assert!(
            dead_req.is_some(),
            "cycle {cycle} step 7: missing loadingFailed 127.0.0.1:1/dead event in failed_events: {}",
            serde_json::to_string_pretty(&failed_events).unwrap_or_default()
        );

        let req_id_500 = fail_500["request_id"]
            .as_str()
            .expect("500 event missing request_id");
        let body_res = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "network_body", "request_id": req_id_500 }),
            &format!("cycle {cycle} step 7: network_body"),
        );
        let body_str = body_res["body"].as_str().unwrap_or("");
        assert!(
            body_str.contains("E_BOOM") && body_str.contains("db timeout"),
            "cycle {cycle} step 7: expected E_BOOM and db timeout in body, got: {body_res}"
        );

        // 8. inspect_element(selector="#theme-box")
        let inspected = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "inspect_element", "selector": "#theme-box" }),
            &format!("cycle {cycle} step 8: inspect_element #theme-box"),
        );
        assert_eq!(inspected["tag"], "div");
        assert!(
            inspected["rect"]["width"].as_f64().unwrap_or(0.0) > 0.0,
            "cycle {cycle} step 8: expected rect.width > 0, got: {inspected}"
        );
        assert!(
            inspected["computed_style"]["display"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "cycle {cycle} step 8: expected populated computed_style, got: {inspected}"
        );
        assert!(
            inspected["outer_html"]
                .as_str()
                .is_some_and(|s| s.contains("theme-box") && s.contains("Theme Probe Box")),
            "cycle {cycle} step 8: expected populated outer_html, got: {inspected}"
        );

        // 9. storage
        let storage = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "storage" }),
            &format!("cycle {cycle} step 9: storage"),
        );
        assert_eq!(storage["localStorage"]["nola_ls"], "ls_val");
        assert_eq!(storage["sessionStorage"]["nola_ss"], "ss_val");
        let cookies = storage["cookies"].as_array().expect("cookies array");
        assert!(
            cookies.iter().any(|c| {
                c.get("name").and_then(|v| v.as_str()) == Some("nola_ck")
                    && c.get("value").and_then(|v| v.as_str()) == Some("ck_val")
            }),
            "cycle {cycle} step 9: expected cookie nola_ck=ck_val, got: {storage}"
        );

        // 10. emulate(width=390, height=844, mobile=true, color_scheme="dark")
        exec_ok(
            &tool,
            &ctx,
            json!({
                "action": "emulate",
                "width": 390,
                "height": 844,
                "mobile": true,
                "color_scheme": "dark"
            }),
            &format!("cycle {cycle} step 10: emulate"),
        );
        let emulated = exec_ok(
            &tool,
            &ctx,
            json!({
                "action": "eval",
                "expression": "window.innerWidth === 390 && window.matchMedia('(prefers-color-scheme: dark)').matches"
            }),
            &format!("cycle {cycle} step 10: eval emulate media+viewport"),
        );
        assert_eq!(
            emulated["value"], true,
            "cycle {cycle} step 10: emulate viewport/dark-mode check failed: {emulated}"
        );
        let dark_box = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "inspect_element", "selector": "#theme-box" }),
            &format!("cycle {cycle} step 10: inspect dark #theme-box"),
        );
        assert_eq!(
            dark_box["computed_style"]["backgroundColor"], "rgb(17, 17, 17)",
            "cycle {cycle} step 10: expected dark theme CSS backgroundColor rgb(17, 17, 17)"
        );

        // 11. screenshot(full_page=true) AND screenshot(selector="#theme-box") + 0 leaked temp PNGs
        let full_shot = tool.execute(&ctx, json!({ "action": "screenshot", "full_page": true }));
        let (full_w, full_h) =
            assert_valid_png_attachment(&full_shot, &format!("cycle {cycle} full_page screenshot"));
        assert!(
            full_w > 0 && full_h >= 2400,
            "cycle {cycle} step 11: expected full_page height >= 2400, got {full_w}x{full_h}"
        );

        let elem_shot = tool.execute(
            &ctx,
            json!({ "action": "screenshot", "selector": "#theme-box" }),
        );
        let (elem_w, elem_h) =
            assert_valid_png_attachment(&elem_shot, &format!("cycle {cycle} element screenshot"));
        assert!(
            elem_w >= 200 && elem_w <= 280 && elem_h >= 70 && elem_h <= 130,
            "cycle {cycle} step 11: expected clipped #theme-box dimensions around 240x100, got {elem_w}x{elem_h}"
        );

        let shots_after = count_leaked_shot_files();
        assert_eq!(
            shots_after, shots_before,
            "cycle {cycle} step 11: leaked nola-browser-shot-*.png files in temp_dir (before={shots_before}, after={shots_after})"
        );

        // 12. new_tab -> wait_for(url_contains) -> tabs (>= 2) -> switch_page -> close_tab -> stop
        let created_tab = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "new_tab", "url": format!("{base_url}/page2") }),
            &format!("cycle {cycle} step 12: new_tab /page2"),
        );
        let page2_tid = created_tab["target_id"]
            .as_str()
            .expect("new_tab missing target_id")
            .to_string();

        let waited_url = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "wait_for", "url_contains": "/page2", "timeout_ms": 5000 }),
            &format!("cycle {cycle} step 12: wait_for url_contains=/page2"),
        );
        assert_eq!(
            waited_url["matched"], true,
            "cycle {cycle} step 12: wait_for(url_contains='/page2') did not match"
        );

        let tabs = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "tabs" }),
            &format!("cycle {cycle} step 12: tabs"),
        );
        let tab_count = tabs["count"].as_u64().unwrap_or(0);
        assert!(
            tab_count >= 2,
            "cycle {cycle} step 12: expected >= 2 tabs, got {tab_count}: {tabs}"
        );

        // Switch back to main page tab by title/url substring, verify active page switched
        let switched = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "switch_page", "url_substring": "Nola Codex CDP Debug SPA" }),
            &format!("cycle {cycle} step 12: switch_page back to main"),
        );
        assert_eq!(switched["ok"], true);
        let active_title = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "eval", "expression": "document.title" }),
            &format!("cycle {cycle} step 12: verify switched tab title"),
        );
        assert_eq!(active_title["value"], "Nola Codex CDP Debug SPA");

        // Close the /page2 tab explicitly
        let closed = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "close_tab", "target_id": page2_tid }),
            &format!("cycle {cycle} step 12: close_tab /page2"),
        );
        assert_eq!(closed["ok"], true);

        let stopped = exec_ok(
            &tool,
            &ctx,
            json!({ "action": "stop" }),
            &format!("cycle {cycle} step 12: stop"),
        );
        assert_eq!(stopped["stopped"], true);
    }

    assert_eq!(
        count_leaked_shot_files(),
        shots_before,
        "final check: leaked nola-browser-shot-*.png files in temp_dir"
    );
}

#[test]
#[ignore = "requires apps/windows Playwright and Chrome for Testing"]
fn attached_chrome_extension_workflow() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let server = LocalSpaServer::start();
    let temp = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(temp.path()).with_session_id("attached-e2e");
    let bridge = ctx.browser.native_bridge().clone();
    let mut child = Command::new("node")
        .arg("../../apps/web/tests/attached_chrome_worker.mjs")
        .arg(temp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    output.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");
    let run = |action: &str, mut args: Value| {
        args["target"] = json!("attached");
        args["action"] = json!(action);
        args["nola_owner_id"] = json!("untrusted");
        exec_ok(&BrowserTool, &ctx, args, action)
    };
    // Keep the real browser worker alive across calls and route each receipt by ID.
    let finished = Arc::new(AtomicBool::new(false));
    let done = finished.clone();
    let relay = thread::spawn(move || {
        while !done.load(Ordering::Relaxed) {
            let Some(command) = bridge.poll_next() else {
                thread::sleep(Duration::from_millis(10));
                continue;
            };
            assert_eq!(command["args"]["nola_owner_id"], "attached-e2e");
            writeln!(input, "{command}").unwrap();
            let mut response = String::new();
            output.read_line(&mut response).unwrap();
            bridge.submit_result(
                command["command_id"].as_str().unwrap().into(),
                serde_json::from_str(&response).unwrap(),
            );
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run("navigate", json!({"url": format!("{}/", server.base_url())}));
        let tabs = run("tabs", json!({}));
        let index = tabs["active_index"].as_u64().unwrap() - 1;
        run("switch_page", json!({"tab_index": index}));
        let page = run("snapshot", json!({}));
        assert!(page.get("page_html").is_none());
        assert!(page["interactive_elements"].as_array().unwrap().iter()
            .any(|item| item["selector"] == "#text-input"));
        for text in ["first", "second"] {
            run("type_text", json!({"selector":"#text-input", "text":text, "clear":true}));
        }
        let after = run("snapshot", json!({}));
        assert!(after["interactive_elements"].as_array().unwrap().iter()
            .any(|item| item["selector"] == "#text-input" && item["text"] == "second"));
        assert_eq!(run("status", json!({}))["running"], true);
    }));
    finished.store(true, Ordering::Relaxed);
    relay.join().unwrap();
    assert!(child.wait().unwrap().success());
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
