// SPDX-License-Identifier: AGPL-3.0-only
//! Real sustained Computer Control persistent-worker soak & contract E2E tests.
//!
//! Exercises the real `python3 computer_helper.py --serve` persistent worker via `ComputerTool`
//! using safe, non-destructive read-only / validation-only actions so the host desktop is never
//! disturbed.

// Desktop control exists only on these hosts.
#![cfg(any(target_os = "macos", windows))]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use nola_tools::computer::ComputerTool;
use nola_tools::{ToolContext, ToolHandler};
use serde_json::{json, Value};

/// Serialize tests in this integration binary because `ComputerTool` shares a process-global
/// persistent worker pool and `NEXT_REQ_ID` counter.
static WORKER_TEST_LOCK: Mutex<()> = Mutex::new(());

fn payload_json(res: &nola_types::ToolExecutionResult) -> Value {
    res.payload.to_model_value()
}

fn error_message(res: &nola_types::ToolExecutionResult) -> String {
    let val = payload_json(res);
    val.get("message")
        .or_else(|| val.get("text"))
        .or_else(|| val.get("error"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn extract_req_id(res: &nola_types::ToolExecutionResult) -> Option<u64> {
    payload_json(res).get("req_id").and_then(|v| v.as_u64())
}

/// Find the live child `python3 ... computer_helper_*.py --serve` PID spawned by this test process.
#[cfg(unix)]
fn find_child_worker_pids() -> Vec<i32> {
    let my_pid = std::process::id().to_string();
    let out = Command::new("pgrep")
        .args(["-P", &my_pid, "-f", "computer_helper_.*--serve"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|line| line.trim().parse::<i32>().ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn list_pngs_in_dir(dir: &Path) -> BTreeSet<PathBuf> {
    let mut set = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("png") {
                set.insert(path);
            }
        }
    }
    set
}

fn list_computer_temp_pngs() -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let dirs = [
        PathBuf::from("/tmp/computer"),
        std::env::temp_dir().join("computer"),
    ];
    for dir in &dirs {
        found.extend(list_pngs_in_dir(dir));
    }
    // Also catch any `computer-zoom-*.png` directly in temp_dir or `/tmp`.
    for root in [PathBuf::from("/tmp"), std::env::temp_dir()] {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("computer-") && name.ends_with(".png") {
                        found.insert(path);
                    }
                }
            }
        }
    }
    found
}

fn parse_status_bool(status_text: &str, prefix: &str) -> Option<bool> {
    status_text.lines().find_map(|line| {
        line.trim()
            .strip_prefix(prefix)
            .map(|rest| rest.trim().eq_ignore_ascii_case("true"))
    })
}

#[test]
fn sustained_30_iteration_persistent_worker_soak() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = ToolContext::new(".");

    // Warm up the persistent worker and capture its PID.
    let warmup = ComputerTool.execute(&ctx, json!({"action": "status"}));
    assert!(
        !warmup.is_error,
        "warmup computer status failed: {:?}",
        payload_json(&warmup)
    );
    assert!(payload_json(&warmup).get("screenshot_path").is_none());
    let wait = ComputerTool.execute(&ctx, json!({
        "action":"wait", "duration_ms":1, "include_screenshot":false, "screenshot":true
    }));
    assert!(!wait.is_error && wait.media.is_empty());
    assert!(payload_json(&wait).get("screenshot_path").is_none());
    let mut cancelled = ToolContext::new(".");
    cancelled.cancel = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let skipped = ComputerTool.execute(&cancelled, json!({"action":"wait", "duration_ms":500, "screenshot":false}));
    assert!(skipped.is_error && error_message(&skipped).contains("cancelled"));
    assert_eq!(extract_req_id(&wait), Some(extract_req_id(&warmup).unwrap() + 1));
    let mut prev_req_id = extract_req_id(&wait).expect("warmup status must include req_id");

    #[cfg(unix)]
    let initial_pids = find_child_worker_pids();
    #[cfg(unix)]
    assert_eq!(
        initial_pids.len(),
        1,
        "expected exactly 1 persistent worker child process, found: {initial_pids:?}"
    );

    let actions: Vec<(&str, Value)> = vec![
        ("status", json!({"action": "status"})),
        ("list_apps", json!({"action": "list_apps"})),
        ("list_windows", json!({"action": "list_windows", "max_windows": 20})),
        ("get_position", json!({"action": "get_position"})),
        (
            "accessibility_snapshot",
            json!({"action": "accessibility_snapshot", "max_elements": 20}),
        ),
        (
            "find_text",
            json!({
                "action": "find_text",
                "text": "__NolaSoakProbeNonExistentText_9999__",
                "include_ocr": false,
                "max_elements": 20
            }),
        ),
        (
            "focus_window_nonexistent",
            json!({
                "action": "focus_window",
                "window": "__NolaNonExistentWindow_9999__",
                "screenshot": false
            }),
        ),
    ];

    for iter in 0..30usize {
        let (label, args) = &actions[iter % actions.len()];
        let res = ComputerTool.execute(&ctx, args.clone());
        let val = payload_json(&res);
        let msg = error_message(&res);

        // Framing check: monotonic req_id must never desync or disappear.
        let req_id = extract_req_id(&res).unwrap_or_else(|| {
            panic!("iter {iter} ({label}) missing req_id in payload: {val}");
        });
        assert!(
            req_id > prev_req_id,
            "iter {iter} ({label}) req_id not strictly monotonic: prev={prev_req_id}, got={req_id}"
        );
        prev_req_id = req_id;

        // No Python tracebacks, NameError (e.g., missing `import re`), or worker desyncs.
        assert!(
            !msg.contains("NameError") && !msg.contains("Traceback") && !msg.contains("desync"),
            "iter {iter} ({label}) hit Python/framing crash: {msg}"
        );
        assert_ne!(
            val.get("error").and_then(|v| v.as_str()),
            Some("computer_worker_error"),
            "iter {iter} ({label}) hit worker transport error: {val}"
        );

        match *label {
            "status" => {
                assert!(!res.is_error, "iter {iter} status failed: {val}");
                let text = val.get("text").and_then(|v| v.as_str()).unwrap_or("");
                assert!(
                    text.contains("Supported actions:"),
                    "iter {iter} status missing Supported actions: {text}"
                );
            }
            "get_position" => {
                #[cfg(target_os = "macos")]
                assert!(!res.is_error, "iter {iter} get_position failed: {val}");
            }
            "focus_window_nonexistent" => {
                assert!(
                    res.is_error,
                    "iter {iter} focus_window for nonexistent title must return error, got: {val}"
                );
                assert!(
                    !msg.contains("app, title, or index is required"),
                    "iter {iter} focus_window rejected `window` alias: {msg}"
                );
            }
            _ => {
                // Other OS-facing actions may succeed or return an honest TCC/Automation error
                // in headless/CLI contexts; both are acceptable as long as framing is intact.
            }
        }
    }

    #[cfg(unix)]
    {
        let final_pids = find_child_worker_pids();
        assert_eq!(
            final_pids, initial_pids,
            "persistent worker PID changed during 30-iteration soak: before={initial_pids:?}, after={final_pids:?}"
        );
    }

    println!(
        "30-iteration sustained persistent worker soak PASSED (final req_id={prev_req_id})"
    );
}

#[test]
fn parameter_aliases_and_validation_on_real_worker() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = ToolContext::new(".");

    // 1. `drag` with missing `end_x` using `x`/`y` aliases -> clean validation error mentioning `end_x`
    let drag_res = ComputerTool.execute(
        &ctx,
        json!({
            "action": "drag",
            "x": 100,
            "y": 100,
            "end_y": 200,
            "screenshot": false
        }),
    );
    assert!(drag_res.is_error, "drag missing end_x must fail");
    let drag_msg = error_message(&drag_res);
    assert!(
        extract_req_id(&drag_res).is_some(),
        "drag error must include req_id"
    );
    assert!(
        drag_msg.contains("end_x"),
        "drag missing end_x should mention 'end_x' (not start_x/x/y), got: {drag_msg}"
    );
    assert!(
        !drag_msg.contains("Traceback") && !drag_msg.contains("NameError"),
        "drag crashed instead of validating: {drag_msg}"
    );

    // 2. `hotkey` with invalid key & case-insensitive modifiers -> structured validation error
    let hk_invalid_key = ComputerTool.execute(
        &ctx,
        json!({
            "action": "hotkey",
            "keys": ["cmd", "NotARealKey_XYZ"],
            "screenshot": false
        }),
    );
    assert!(hk_invalid_key.is_error, "hotkey with invalid key must fail");
    let hk_msg = error_message(&hk_invalid_key);
    assert!(
        extract_req_id(&hk_invalid_key).is_some(),
        "hotkey error must include req_id"
    );
    assert!(
        hk_msg.contains("key is not supported"),
        "hotkey with lowercase 'cmd' modifier + invalid key should fail on key, not modifier; got: {hk_msg}"
    );

    // Also verify all-modifier chord (case-insensitive `ctrl`, `opt`, `shift`, `Command`)
    let hk_mod_key = ComputerTool.execute(
        &ctx,
        json!({
            "action": "hotkey",
            "keys": ["ctrl", "opt", "shift", "Command"],
            "screenshot": false
        }),
    );
    assert!(hk_mod_key.is_error, "hotkey ending in modifier must fail");
    let hk_mod_msg = error_message(&hk_mod_key);
    assert!(
        hk_mod_msg.contains("key must be a non-modifier key"),
        "expected non-modifier key error, got: {hk_mod_msg}"
    );

    // Verify punctuation key `/` passes key check if modifier is invalid -> fails on modifier
    let hk_punct = ComputerTool.execute(
        &ctx,
        json!({
            "action": "hotkey",
            "keys": ["NotAModifier", "/"],
            "screenshot": false
        }),
    );
    assert!(hk_punct.is_error, "hotkey with invalid modifier must fail");
    let hk_punct_msg = error_message(&hk_punct);
    assert!(
        hk_punct_msg.contains("modifier is not supported"),
        "expected modifier error for invalid modifier with '/' key, got: {hk_punct_msg}"
    );

    // 3. `perform_window_action` with `window` and `window_action` aliases
    let win_res = ComputerTool.execute(
        &ctx,
        json!({
            "action": "perform_window_action",
            "window": "__NolaNonExistent__",
            "window_action": "minimize",
            "screenshot": false
        }),
    );
    assert!(win_res.is_error, "perform_window_action on nonexistent window must fail");
    let win_msg = error_message(&win_res);
    assert!(
        extract_req_id(&win_res).is_some(),
        "perform_window_action error must include req_id"
    );
    assert!(
        !win_msg.contains("app, title, or index is required"),
        "perform_window_action did not accept `window` alias: {win_msg}"
    );
    assert!(
        !win_msg.contains("action is invalid") && !win_msg.contains("action is required"),
        "perform_window_action did not accept `window_action` alias: {win_msg}"
    );
    assert!(
        win_msg.contains("no visible window matched")
            || win_msg.to_lowercase().contains("permission")
            || win_msg.to_lowercase().contains("authorized")
            || win_msg.to_lowercase().contains("assistive"),
        "unexpected perform_window_action error: {win_msg}"
    );

    // 4. `perform_element_action` with `element_id` and `element_action` aliases
    let elem_oob = ComputerTool.execute(
        &ctx,
        json!({
            "action": "perform_element_action",
            "element_id": 99999,
            "element_action": "AXPress"
        }),
    );
    assert!(elem_oob.is_error, "perform_element_action with element_id=99999 must fail");
    let elem_oob_msg = error_message(&elem_oob);
    assert!(
        extract_req_id(&elem_oob).is_some(),
        "perform_element_action error must include req_id"
    );
    assert!(
        !elem_oob_msg.contains("query or index is required"),
        "perform_element_action did not accept `element_id` alias: {elem_oob_msg}"
    );
    assert!(
        !elem_oob_msg.contains("action is invalid") && !elem_oob_msg.contains("action is required"),
        "perform_element_action did not accept `element_action` alias: {elem_oob_msg}"
    );

    // Also test in-range `element_id: 499` + `element_action: "AXPress"` so BOTH aliases pass
    // parameter validation and reach the accessibility element lookup.
    let elem_in_range = ComputerTool.execute(
        &ctx,
        json!({
            "action": "perform_element_action",
            "element_id": 499,
            "max_elements": 1,
            "role": "AXNolaNonExistentTestRole",
            "element_action": "AXPress"
        }),
    );
    assert!(elem_in_range.is_error, "perform_element_action for element_id=499 should fail cleanly");
    let elem_in_range_msg = error_message(&elem_in_range);
    assert!(
        !elem_in_range_msg.contains("query or index is required")
            && !elem_in_range_msg.contains("action is invalid")
            && !elem_in_range_msg.contains("action is required"),
        "perform_element_action rejected element_id or element_action alias: {elem_in_range_msg}"
    );

    println!(
        "Parameter alias & validation checks PASSED:\n  drag={drag_msg}\n  hotkey={hk_msg}\n  win={win_msg}\n  elem_99999={elem_oob_msg}\n  elem_499={elem_in_range_msg}"
    );
}

#[test]
fn worker_crash_auto_recovery_and_no_temp_png_leak() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = ToolContext::new(".");

    // Snapshot existing temp PNGs before running any screenshot/zoom calls.
    let before_pngs = list_computer_temp_pngs();

    // Ensure worker is alive.
    let init = ComputerTool.execute(&ctx, json!({"action": "status"}));
    assert!(!init.is_error, "initial status failed: {:?}", payload_json(&init));
    let mut last_req_id = extract_req_id(&init).expect("status missing req_id");

    #[cfg(unix)]
    {
        let recovery_actions = [
            json!({"action": "status"}),
            json!({"action": "get_position"}),
            // Exercise the native worker even on machines with Codex installed.
            json!({"action": "list_apps", "include_background": true}),
        ];

        for (round, action) in recovery_actions.iter().enumerate() {
            let pids_before = find_child_worker_pids();
            assert_eq!(
                pids_before.len(),
                1,
                "round {round}: expected 1 live worker before kill, found {pids_before:?}"
            );
            let victim_pid = pids_before[0];

            // Hard-kill the persistent worker to simulate an unexpected crash.
            let rc = unsafe { libc::kill(victim_pid, libc::SIGKILL) };
            assert_eq!(rc, 0, "round {round}: failed to SIGKILL worker pid {victim_pid}");
            std::thread::sleep(Duration::from_millis(30));

            // Immediately invoke a read-only action; ComputerTool must auto-respawn and succeed.
            let res = ComputerTool.execute(&ctx, action.clone());
            assert!(
                !res.is_error,
                "round {round}: read-only action failed to auto-recover after SIGKILL: {:?}",
                payload_json(&res)
            );
            let req_id = extract_req_id(&res).expect("recovered call missing req_id");
            assert!(
                req_id > last_req_id,
                "round {round}: req_id did not advance after recovery ({last_req_id} -> {req_id})"
            );
            last_req_id = req_id;

            let pids_after = find_child_worker_pids();
            assert_eq!(
                pids_after.len(),
                1,
                "round {round}: expected 1 fresh worker after recovery, found {pids_after:?}"
            );
            assert_ne!(
                pids_after[0], victim_pid,
                "round {round}: worker PID did not change after SIGKILL"
            );
        }
    }

    // An invalid display cannot be captured, but the wait has already completed.
    let observed = ComputerTool.execute(&ctx, json!({
        "action":"wait", "duration_ms":1, "include_screenshot":true, "display_index":0
    }));
    let receipt = payload_json(&observed);
    assert!(!observed.is_error && observed.media.is_empty());
    assert_eq!(receipt["post_action_screenshot"], false);
    assert!(receipt["screenshot_warning"].is_string());

    // Exercise screenshot & zoom and verify zero leaked PNGs in `/tmp/computer` / temp dir.
    let shot = ComputerTool.execute(&ctx, json!({"action": "screenshot"}));
    if !shot.is_error {
        assert!(
            !shot.media.is_empty(),
            "successful screenshot must attach media"
        );
        let val = payload_json(&shot);
        assert!(
            val.get("coordinate_space").is_some(),
            "successful screenshot must include coordinate_space metadata"
        );
        if let Some(sp) = val.get("screenshot_path").and_then(|v| v.as_str()) {
            assert!(
                !Path::new(sp).exists(),
                "auto-generated screenshot PNG leaked on disk: {sp}"
            );
        }
    }

    let zoom = ComputerTool.execute(
        &ctx,
        json!({"action": "zoom", "region": {"x": 0, "y": 0, "width": 100, "height": 100}}),
    );
    if !zoom.is_error {
        assert!(!zoom.media.is_empty(), "successful zoom must attach media");
        let val = payload_json(&zoom);
        if let Some(sp) = val.get("screenshot_path").and_then(|v| v.as_str()) {
            assert!(
                !Path::new(sp).exists(),
                "auto-generated zoom PNG leaked on disk: {sp}"
            );
        }
    }

    let after_pngs = list_computer_temp_pngs();
    let leaked: Vec<&PathBuf> = after_pngs.difference(&before_pngs).collect();
    assert!(
        leaked.is_empty(),
        "leaked temp PNG files after computer worker soak: {leaked:?}"
    );

    println!("Worker crash auto-recovery (3 SIGKILL rounds) & zero-PNG-leak check PASSED");
}

#[test]
fn tcc_error_honesty_check() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = ToolContext::new(".");

    let status = ComputerTool.execute(&ctx, json!({"action": "status"}));
    assert!(
        !status.is_error,
        "computer status failed: {:?}",
        payload_json(&status)
    );
    let status_text = payload_json(&status)
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let ax_granted = parse_status_bool(&status_text, "Accessibility permission:")
        .expect("status output must report Accessibility permission");
    let screen_granted = parse_status_bool(&status_text, "Screen recording permission:")
        .expect("status output must report Screen recording permission");

    println!(
        "TCC status in test environment: accessibility={ax_granted}, screen_recording={screen_granted}"
    );

    // Screen Recording honesty check:
    let shot = ComputerTool.execute(&ctx, json!({"action": "screenshot"}));
    let zoom = ComputerTool.execute(
        &ctx,
        json!({"action": "zoom", "region": {"x": 0, "y": 0, "width": 80, "height": 80}}),
    );
    if !screen_granted {
        assert!(
            shot.is_error,
            "Screen Recording TCC is denied, but screenshot silently returned ok: {:?}",
            payload_json(&shot)
        );
        let shot_msg = error_message(&shot).to_lowercase();
        assert!(
            shot_msg.contains("screen recording") || shot_msg.contains("permission"),
            "screenshot TCC error is not honest/clear: {shot_msg}"
        );

        assert!(
            zoom.is_error,
            "Screen Recording TCC is denied, but zoom silently returned ok: {:?}",
            payload_json(&zoom)
        );
        let zoom_msg = error_message(&zoom).to_lowercase();
        assert!(
            zoom_msg.contains("screen recording") || zoom_msg.contains("permission"),
            "zoom TCC error is not honest/clear: {zoom_msg}"
        );
    }

    // Accessibility honesty check:
    let ax = ComputerTool.execute(
        &ctx,
        json!({"action": "accessibility_snapshot", "max_elements": 20}),
    );
    if !ax_granted {
        assert!(
            ax.is_error,
            "Accessibility TCC is denied, but accessibility_snapshot silently returned ok: {:?}",
            payload_json(&ax)
        );
        let ax_msg = error_message(&ax).to_lowercase();
        assert!(
            ax_msg.contains("accessibility")
                || ax_msg.contains("assistive")
                || ax_msg.contains("permission")
                || ax_msg.contains("authorized"),
            "accessibility_snapshot TCC error is not honest/clear: {ax_msg}"
        );
    }

    let wins = ComputerTool.execute(&ctx, json!({"action": "list_windows", "max_windows": 20}));
    if !ax_granted {
        assert!(
            wins.is_error,
            "Accessibility TCC is denied, but list_windows silently returned ok: {:?}",
            payload_json(&wins)
        );
        let wins_msg = error_message(&wins).to_lowercase();
        assert!(
            wins_msg.contains("accessibility")
                || wins_msg.contains("assistive")
                || wins_msg.contains("permission")
                || wins_msg.contains("authorized"),
            "list_windows TCC error is not honest/clear: {wins_msg}"
        );
    }

    println!("TCC error honesty check PASSED");
}

#[cfg(target_os = "macos")]
#[test]
fn localized_permission_guidance_across_turns() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = ToolContext::new(".");
    for (locale, settings) in [
        ("zh-Hans", "隐私与安全性"),
        ("zh-Hant", "隱私權與安全性"),
        ("en", "Privacy & Security"),
        ("ja", "プライバシーとセキュリティ"),
        ("ko", "개인정보 보호 및 보안"),
        ("de", "Datenschutz & Sicherheit"),
        ("es", "Privacidad y seguridad"),
        ("fr", "Confidentialité et sécurité"),
        ("ru", "Конфиденциальность и безопасность"),
    ] {
        ctx.locale = locale;
        let status = ComputerTool.execute(&ctx, json!({"action":"status"}));
        assert!(!status.is_error);
        let details = &payload_json(&status)["details"];
        let ax = details["accessibility_permission"] == false;
        let screen = details["screen_recording_permission"] == false;
        if ax || screen {
            assert!(status.payload.ui_summary().contains(settings));
        }
        for (denied, action, kind) in [
            (ax, "accessibility_snapshot", "accessibility"),
            (screen, "screenshot", "screen_recording"),
        ] {
            if !denied {
                continue;
            }
            let result = ComputerTool.execute(&ctx, json!({"action":action, "locale":"invalid"}));
            assert!(result.is_error);
            assert_eq!(payload_json(&result)["permission_required"], kind);
            assert!(result.payload.ui_summary().contains(settings));
            println!("{locale}: {}", result.payload.ui_summary());
        }
        if ax && screen {
            for args in [
                json!({"action":"read_text"}),
                json!({"action":"find_text", "text":"Nola"}),
            ] {
                let result = ComputerTool.execute(&ctx, args);
                assert!(result.is_error);
                assert!(result.payload.ui_summary().contains(settings));
            }
        }
        if screen {
            let wait = ComputerTool.execute(&ctx, json!({
                "action":"wait", "duration_ms":0, "include_screenshot":true, "settle_ms":0
            }));
            assert!(!wait.is_error);
            assert_eq!(payload_json(&wait)["post_action_screenshot"], false);
            assert!(wait.payload.ui_summary().contains(settings));
        }
    }
}

/// Exercise the real native worker even on a developer Mac with Codex installed.
/// Re-enter the harness to avoid changing the parent process's discovery path.
#[cfg(target_os = "macos")]
#[test]
fn real_native_computer_without_codex_plugin() {
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let work = tempfile::tempdir().unwrap();
    if std::env::var_os("NOLA_E2E_CUA_EMPTY_HOME").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "real_native_computer_without_codex_plugin",
                "--test-threads=1",
            ])
            .env("NOLA_REAL_HOME", work.path())
            .env("NOLA_E2E_CUA_EMPTY_HOME", "1")
            .env_remove("OPENAI_API_KEY")
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let home = PathBuf::from(std::env::var_os("NOLA_REAL_HOME").unwrap());
    assert!(home.is_dir() && !home.join(".codex").exists());
    let ctx = ToolContext::new(work.path()).with_session_id(nola_types::new_id());
    let apps = json!({"action":"list_apps"});
    assert!(nola_tools::computer::try_codex(&ctx, &apps, || false).is_none());
    // The native worker validates the limit before it sends any Apple events.
    let rejected = ComputerTool.execute(&ctx, json!({"action":"list_apps","max_apps":0}));
    assert!(rejected.is_error);
    assert!(error_message(&rejected).contains("max_apps"));
    let status = ComputerTool.execute(&ctx, json!({"action":"status"}));
    assert!(!status.is_error);
    assert!(extract_req_id(&status).is_some());
    assert!(!home.join(".codex").exists());
}

/// Opt in on a Mac with the signed app and its Computer Use plugin enabled.
/// No model turn or UI mutation, no app names or snapshots in the test log.
#[cfg(target_os = "macos")]
#[test]
fn real_codex_computer_use_routes_and_fails_closed() {
    if std::env::var("NOLA_E2E_CODEX_COMPUTER_USE").as_deref() != Ok("1") {
        return;
    }
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let work = tempfile::tempdir().unwrap();
    let mut ctx = ToolContext::new(work.path()).with_session_id(nola_types::new_id());
    let requested = std::sync::Arc::new(Mutex::new(Vec::new()));
    let recorded = requested.clone();
    ctx.desktop_approval = Some(std::sync::Arc::new(move |_, params, _| {
        recorded.lock().unwrap().push(params.clone());
        false
    }));
    let list = || ComputerTool.execute(&ctx, json!({"action":"list_apps"}));
    let first = list();
    let payload = payload_json(&first);
    assert!(!first.is_error, "Computer Use unavailable, backend={:?}, code={:?}", payload.get("backend"), payload.get("error"));
    assert_eq!(payload["backend"], "codex_computer_use");
    let rows = payload["details"]["apps"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(serde_json::to_vec(&payload).unwrap().len() < nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES);
    let second = list();
    assert!(!second.is_error);
    assert!(extract_req_id(&second).unwrap() > extract_req_id(&first).unwrap());
    let absent = ComputerTool.execute(&ctx, json!({"action":"observe", "app":format!("nola.e2e.{}", nola_types::new_id())}));
    assert!(absent.is_error);
    assert_eq!(payload_json(&absent)["backend"], "codex_computer_use");
    assert_eq!(payload_json(&absent)["do_not_replay"], true);
    assert!(requested.lock().unwrap().is_empty());
    if let Some(calc) = rows.iter().find(|a| a["bundle_id"] == "com.apple.calculator") {
        // A display name must resolve to exactly this bundle ID before the
        // real broker asks for access. Decline, then check for no AX replay.
        let denied = ComputerTool.execute(&ctx, json!({"action":"observe","app":calc["name"]}));
        let prompts = requested.lock().unwrap();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["app"], "com.apple.calculator");
        assert_eq!(prompts[0]["requested_action"], "observe");
        assert!(denied.is_error);
        assert_eq!(payload_json(&denied)["backend"], "codex_computer_use");
        assert_eq!(payload_json(&denied)["do_not_replay"], true);
    }
    let invalid = ComputerTool.execute(&ctx, json!({"action":"click_element","element_id":"cua:expired:1"}));
    assert!(invalid.is_error);
    assert_eq!(payload_json(&invalid)["do_not_replay"], true);
}
