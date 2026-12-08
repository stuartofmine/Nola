// SPDX-License-Identifier: Apache-2.0
//! Real-environment end-to-end tests for the compiled `nola` binary, Seatbelt sandbox,
//! external agent discovery under macOS GUI isolation, eager web tools, and non-blocking
//! model catalog lookups.
//!
//! Zero mock JSON fixtures: every test exercises real binaries, real SQLite stores,
//! real HTTP endpoints, and real OS isolation constraints.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_local_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

#[test]
fn real_nola_web_isolated_macos_gui_env_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("e2e-nola.db");
    let ws_dir = tmp.path().join("workspace");
    let isolated_tmp = tmp.path().join("NolaTemporary");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&isolated_tmp).unwrap();

    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let web_root = repo_root().join("apps/web");

    let real_home = std::env::var_os("HOME").map(PathBuf::from);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nola"));
    cmd.args([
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
    .env("TMPDIR", &isolated_tmp)
    .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    // Simulate real macOS GUI runtime isolation (HOME inside Application Support/Nola/Runtime/Home).
    #[cfg(target_os = "macos")]
    if let Some(ref rh) = real_home {
        let isolated_home = rh.join("Library/Application Support/Nola/Runtime/Home");
        let isolated_cfg = rh.join("Library/Application Support/Nola/Configuration");
        let isolated_data = rh.join("Library/Application Support/Nola/Data");
        cmd.env("HOME", &isolated_home)
            .env("XDG_CONFIG_HOME", &isolated_cfg)
            .env("XDG_DATA_HOME", &isolated_data)
            .env_remove("NOLA_REAL_HOME");
    }

    let child = ChildGuard(cmd.spawn().expect("spawn real nola web binary"));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // 1. Wait for /api/health to report ready.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut healthy = false;
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(format!("{base_url}/api/health")).send() {
            if resp.status().is_success() {
                healthy = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    assert!(healthy, "real nola web server failed to become healthy on {base_url}");

    // 2. Verify /api/execution-backends under isolated macOS GUI env + minimal PATH.
    let backends_resp = client
        .get(format!("{base_url}/api/execution-backends"))
        .send()
        .expect("GET /api/execution-backends");
    assert!(backends_resp.status().is_success());
    let backends_json: Value = backends_resp.json().expect("parse backends json");
    let backends = backends_json["backends"]
        .as_array()
        .expect("backends array");
    let ids: Vec<&str> = backends.iter().filter_map(|b| b["id"].as_str()).collect();
    for expected in ["codex", "claude_code", "antigravity", "opencode"] {
        assert!(
            ids.contains(&expected),
            "missing external backend '{expected}' in {ids:?}"
        );
    }

    #[cfg(target_os = "macos")]
    if let Some(ref rh) = real_home {
        if rh.join(".codex/models_cache.json").is_file() {
            let codex = backends
                .iter()
                .find(|b| b["id"] == "codex")
                .expect("codex entry");
            let models = codex["models"].as_array().cloned().unwrap_or_default();
            assert!(
                !models.is_empty(),
                "codex must discover real models from ~/.codex/models_cache.json under isolated HOME"
            );
        }
        if rh.join(".gemini/antigravity-cli/bin/agy").is_file()
            || rh.join(".local/bin/agy").is_file()
            || Path::new("/opt/homebrew/bin/agy").is_file()
        {
            let agy = backends
                .iter()
                .find(|b| b["id"] == "antigravity")
                .expect("antigravity entry");
            assert_eq!(
                agy["available"].as_bool(),
                Some(true),
                "antigravity must be available under isolated HOME & minimal PATH: {agy}"
            );
        }
    }

    // 3. Verify canonical conversation snapshot + runtime-state strict validation & persistence.
    let created_resp = client
        .post(format!("{base_url}/api/chat/conversations"))
        .header("Origin", &base_url)
        .json(&json!({ "title": "E2E Real Test" }))
        .send()
        .expect("POST /api/chat/conversations");
    assert!(
        created_resp.status().is_success(),
        "POST /api/chat/conversations failed with {}",
        created_resp.status()
    );
    let created: Value = created_resp.json().expect("created conversation json");
    let conv_id = created["id"]
        .as_str()
        .or_else(|| created["conversation_id"].as_str())
        .or_else(|| created["conversation"]["id"].as_str())
        .or_else(|| created["session"]["id"].as_str())
        .unwrap_or_else(|| panic!("missing conversation id in response: {created}"))
        .to_string();

    let snap: Value = client
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-snapshot"))
        .send()
        .expect("GET runtime-snapshot")
        .json()
        .expect("snapshot json");
    assert_eq!(snap["schema_version"].as_u64(), Some(1));

    let patch_ok = client
        .patch(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-state"))
        .header("Origin", &base_url)
        .json(&json!({
            "draft_text": "hello real e2e draft",
            "permission_profile": "cautious"
        }))
        .send()
        .expect("PATCH runtime-state valid");
    assert!(
        patch_ok.status().is_success(),
        "valid runtime-state patch failed: {}",
        patch_ok.status()
    );

    let snap_after: Value = client
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-snapshot"))
        .send()
        .expect("GET runtime-snapshot after patch")
        .json()
        .expect("snapshot json");
    let ctrl = if snap_after["control"].is_object() {
        &snap_after["control"]
    } else {
        &snap_after["control_state"]
    };
    assert_eq!(
        ctrl["draft_text"].as_str(),
        Some("hello real e2e draft"),
        "draft_text missing in snapshot: {snap_after}"
    );
    assert_eq!(
        ctrl["permission_profile"].as_str(),
        Some("cautious"),
        "permission_profile missing in snapshot: {snap_after}"
    );

    // Invalid permission_profile MUST be rejected with 400 and NEVER mutate state.
    let patch_bad = client
        .patch(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-state"))
        .header("Origin", &base_url)
        .json(&json!({ "permission_profile": "bogus_invalid_profile" }))
        .send()
        .expect("PATCH runtime-state invalid");
    assert_eq!(
        patch_bad.status().as_u16(),
        400,
        "invalid permission_profile must be rejected with HTTP 400"
    );

    drop(child);
}

#[test]
fn real_tool_catalog_exposes_web_search_and_web_fetch_eagerly_on_turn_zero() {
    let reg = nola_tools::ToolRegistry::with_builtin_tools();
    let catalog = nola_engine::catalog::ToolCatalog::build_initial(
        &reg,
        nola_types::HostCapabilities::default(),
        nola_engine::catalog::ForceToolSet::Auto,
    );
    let schemas = catalog.compile_preserving_prefix_order(&reg);
    let names: Vec<&str> = schemas.iter().map(|s| s.name.as_str()).collect();
    assert!(
        names.contains(&"web_search"),
        "web_search must be eagerly exposed on Turn 0 without tool_search: {names:?}"
    );
    assert!(
        names.contains(&"web_fetch"),
        "web_fetch must be eagerly exposed on Turn 0 without tool_search: {names:?}"
    );
}

#[test]
fn real_model_catalog_lookup_is_non_blocking_for_mobile_main_thread() {
    let start = Instant::now();
    let _ = nola_app::model_catalog::lookup_known_model_metadata(
        "https://api.openai.com/v1",
        "gpt-5.4",
        true,
    );
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "lookup_known_model_metadata must never block synchronously on network (took {elapsed:?})"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn real_seatbelt_sandbox_compiles_cpp_under_isolated_tmpdir_and_blocks_escape() {
    if !nola_tools::sandbox::probe_seatbelt_available() || !Path::new("/usr/bin/g++").exists() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let isolated_tmp = tmp.path().join("NolaTemporary");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&isolated_tmp).unwrap();

    let src = ws.join("sa.cpp");
    let bin = ws.join("sa");
    std::fs::write(
        &src,
        "#include <iostream>\nint main() { std::cout << \"compiled_real_e2e\\n\"; return 0; }\n",
    )
    .unwrap();

    let sbpl = nola_tools::sandbox::build_seatbelt_profile(
        &ws,
        nola_types::PermissionProfile::Cautious,
        false,
    )
    .expect("build seatbelt profile");

    let compile = Command::new("/usr/bin/sandbox-exec")
        .env("TMPDIR", &isolated_tmp)
        .args([
            "-p",
            &sbpl,
            "/usr/bin/g++",
            "-o",
            bin.to_str().unwrap(),
            src.to_str().unwrap(),
        ])
        .output()
        .expect("spawn sandbox-exec g++");
    assert!(
        compile.status.success(),
        "real g++ failed in seatbelt:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = Command::new("/usr/bin/sandbox-exec")
        .env("TMPDIR", &isolated_tmp)
        .args(["-p", &sbpl, bin.to_str().unwrap()])
        .output()
        .expect("run compiled binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "compiled_real_e2e");

    // Verify sandbox still blocks writing to protected daemon socket path in /tmp.
    let probe = format!("/tmp/nola-application-e2e-escape-{}.sock", std::process::id());
    let escape = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &sbpl, "/bin/bash", "-lc", &format!("touch '{probe}'")])
        .output()
        .expect("escape probe");
    let leaked = Path::new(&probe).exists();
    let _ = std::fs::remove_file(&probe);
    assert!(!escape.status.success() && !leaked, "seatbelt must block /tmp/nola-application-* writes");
}

fn apply_isolated_gui_env(cmd: &mut Command, ws_dir: &Path, db_path: &Path, isolated_tmp: &Path) {
    cmd.env("NOLA_DB_PATH", db_path)
        .env("NOLA_PROJECT_ROOT", ws_dir)
        .env("NOLA_CLI_PROJECT_ROOT", ws_dir)
        .env("TMPDIR", isolated_tmp)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null());

    #[cfg(target_os = "macos")]
    if let Some(real_home) = std::env::var_os("HOME").map(PathBuf::from) {
        let isolated_home = real_home.join("Library/Application Support/Nola/Runtime/Home");
        let isolated_cfg = real_home.join("Library/Application Support/Nola/Configuration");
        let isolated_data = real_home.join("Library/Application Support/Nola/Data");
        cmd.env("HOME", &isolated_home)
            .env("XDG_CONFIG_HOME", &isolated_cfg)
            .env("XDG_DATA_HOME", &isolated_data)
            .env_remove("NOLA_REAL_HOME");
    }
}

fn assert_no_secret_keys_in_json(value: &Value, context: &str) {
    let serialized = serde_json::to_string(value).expect("serialize json");
    for forbidden in [
        "\"access\"",
        "\"refresh\"",
        "\"access_token\"",
        "\"refresh_token\"",
        "\"client_id\"",
        "\"api_key\"",
        "\"secret\"",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "{context} must never leak secret field {forbidden}: {serialized}"
        );
    }
}

#[test]
fn real_nola_cli_and_execution_backends_usage_under_isolated_env() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("cli-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    let isolated_tmp = tmp.path().join("NolaTemporary");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&isolated_tmp).unwrap();

    // 1. Real `nola --help` under isolated macOS GUI env + minimal PATH.
    let mut help_cmd = Command::new(env!("CARGO_BIN_EXE_nola"));
    help_cmd.arg("--help");
    apply_isolated_gui_env(&mut help_cmd, &ws_dir, &db_path, &isolated_tmp);
    let help_out = help_cmd.output().expect("run real nola --help");
    assert!(
        help_out.status.success(),
        "nola --help failed: {}",
        String::from_utf8_lossy(&help_out.stderr)
    );
    let help_stdout = String::from_utf8_lossy(&help_out.stdout);
    assert!(
        help_stdout.contains("nola") && help_stdout.contains("web"),
        "unexpected nola --help output: {help_stdout}"
    );

    // 2. Real `nola version --json` under isolated env.
    let mut ver_cmd = Command::new(env!("CARGO_BIN_EXE_nola"));
    ver_cmd.args(["version", "--json"]);
    apply_isolated_gui_env(&mut ver_cmd, &ws_dir, &db_path, &isolated_tmp);
    let ver_out = ver_cmd.output().expect("run real nola version --json");
    assert!(
        ver_out.status.success(),
        "nola version --json failed: {}",
        String::from_utf8_lossy(&ver_out.stderr)
    );
    let ver_json: Value = serde_json::from_slice(&ver_out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON from nola version --json: {e}"));
    assert!(
        ver_json["version"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "missing version string in {ver_json}"
    );
    assert!(
        ver_json["protocol_version"].as_u64().is_some(),
        "missing protocol_version in {ver_json}"
    );

    // 3. Real `nola web` health + `/api/execution-backends/usage` without OAuth hang + `/api/chatgpt-plan/status`.
    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let web_root = repo_root().join("apps/web");
    let mut web_cmd = Command::new(env!("CARGO_BIN_EXE_nola"));
    web_cmd
        .args([
            "web",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--web-root",
            web_root.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    apply_isolated_gui_env(&mut web_cmd, &ws_dir, &db_path, &isolated_tmp);

    let child = ChildGuard(web_cmd.spawn().expect("spawn real nola web binary"));
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut healthy = false;
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(format!("{base_url}/api/health")).send() {
            if resp.status().is_success() {
                healthy = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    assert!(
        healthy,
        "real nola web server failed to become healthy on {base_url}"
    );

    // `/api/execution-backends/usage` MUST complete without blocking on interactive OAuth prompts.
    let usage_start = Instant::now();
    let usage_resp = client
        .get(format!("{base_url}/api/execution-backends/usage"))
        .send()
        .expect("GET /api/execution-backends/usage");
    assert!(
        usage_resp.status().is_success(),
        "GET /api/execution-backends/usage returned {}",
        usage_resp.status()
    );
    let usage_json: Value = usage_resp.json().expect("parse usage json");
    assert!(
        usage_json["backends"].is_array(),
        "expected backends array in usage response: {usage_json}"
    );
    assert!(
        usage_start.elapsed() < Duration::from_secs(20),
        "execution-backends/usage took too long ({:?})",
        usage_start.elapsed()
    );

    // `/api/chatgpt-plan/status` over HTTP on fresh DB MUST return `signed_out` cleanly without leaking secrets.
    let plan_resp = client
        .get(format!("{base_url}/api/chatgpt-plan/status"))
        .send()
        .expect("GET /api/chatgpt-plan/status");
    assert!(
        plan_resp.status().is_success(),
        "GET /api/chatgpt-plan/status returned {}",
        plan_resp.status()
    );
    let plan_json: Value = plan_resp.json().expect("parse chatgpt-plan status json");
    assert_eq!(
        plan_json["state"].as_str(),
        Some("signed_out"),
        "expected signed_out on fresh isolated DB: {plan_json}"
    );
    assert_no_secret_keys_in_json(&plan_json, "HTTP /api/chatgpt-plan/status");

    drop(child);
}

#[test]
fn real_sqlite_v2_store_wal_fts5_vault_and_rejects_legacy_v1_unmodified() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let v2_db_path = tmp.path().join("nola-v2.db");
    let vault_path = tmp.path().join("nola-v2.vault.json");

    // 1. Open real v2 store, verify SQLite header (user_version = 2, application_id = NOLA), WAL, FTS5, and Vault.
    let store = nola_store::Store::open(&v2_db_path).expect("open real v2 Store");
    store
        .append_event(
            "conv-fts-e2e",
            "message",
            json!({"role": "user", "text": "quantum_alpaca_fts5_sentinel"}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .expect("append real event");
    let hits = store
        .search_events_fts(Some("conv-fts-e2e"), "quantum_alpaca_fts5_sentinel", 5)
        .expect("search_events_fts");
    assert_eq!(
        hits.len(),
        1,
        "FTS5 must index and match real event in v2 store: {hits:?}"
    );

    // Real AES-256-GCM Vault round-trip + ciphertext-at-rest check.
    let vault = nola_store::Vault::open(vault_path.clone()).expect("open real Vault");
    let secret_plaintext = "vault-e2e-plaintext-sentinel-9876543210";
    vault
        .set_secret("e2e:test_key", secret_plaintext)
        .expect("vault set_secret");
    assert_eq!(
        vault.get_secret("e2e:test_key").expect("vault get_secret").as_deref(),
        Some(secret_plaintext)
    );
    let raw_vault_file = std::fs::read_to_string(&vault_path).expect("read vault file on disk");
    assert!(
        !raw_vault_file.contains(secret_plaintext),
        "plaintext secret must never be written unencrypted to vault file"
    );
    drop(vault);
    drop(store);

    // Verify SQLite header bytes directly: magic, user_version = 2 (bytes 60..64), application_id = 0x4E4F4C41 (bytes 68..72).
    let v2_bytes = std::fs::read(&v2_db_path).expect("read v2 sqlite file");
    assert!(v2_bytes.len() >= 100 && &v2_bytes[0..16] == b"SQLite format 3\0");
    let header_user_version = u32::from_be_bytes(v2_bytes[60..64].try_into().unwrap());
    let header_app_id = u32::from_be_bytes(v2_bytes[68..72].try_into().unwrap());
    assert_eq!(
        header_user_version,
        nola_store::NOLA_SQLITE_USER_VERSION,
        "v2 DB must record PRAGMA user_version = 2"
    );
    assert_eq!(
        header_app_id,
        nola_store::NOLA_SQLITE_APPLICATION_ID,
        "v2 DB must record NOLA application_id"
    );

    // If system sqlite3 CLI is available (always true on macOS), also verify PRAGMA journal_mode = wal & user_version = 2.
    if Path::new("/usr/bin/sqlite3").is_file() {
        let out = Command::new("/usr/bin/sqlite3")
            .arg(&v2_db_path)
            .arg("PRAGMA user_version; PRAGMA journal_mode;")
            .output()
            .expect("run sqlite3 pragma check");
        assert!(out.status.success());
        let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_ascii_lowercase())
            .collect();
        assert_eq!(lines, vec!["2", "wal"], "unexpected sqlite3 pragmas: {lines:?}");
    }

    // 2. Real legacy `user_version = 1` SQLite database MUST be explicitly rejected without deletion or mutation.
    let v1_db_path = tmp.path().join("legacy-v1.db");
    if Path::new("/usr/bin/sqlite3").is_file() {
        let create_v1 = Command::new("/usr/bin/sqlite3")
            .arg(&v1_db_path)
            .arg("PRAGMA application_id = 1313819713; PRAGMA user_version = 1; CREATE TABLE legacy_data(note TEXT); INSERT INTO legacy_data VALUES ('must_remain_intact');")
            .output()
            .expect("create real legacy v1 sqlite db");
        assert!(
            create_v1.status.success(),
            "sqlite3 failed creating legacy v1 db: {}",
            String::from_utf8_lossy(&create_v1.stderr)
        );
    } else {
        let mut patched = v2_bytes.clone();
        patched[60..64].copy_from_slice(&1u32.to_be_bytes());
        std::fs::write(&v1_db_path, &patched).expect("write legacy v1 db");
    }
    let v1_before = std::fs::read(&v1_db_path).expect("snapshot legacy v1 bytes");

    let v1_err = match nola_store::Store::open(&v1_db_path) {
        Ok(_) => panic!("Store::open MUST reject legacy user_version = 1 database"),
        Err(e) => e,
    };
    assert!(
        matches!(v1_err, nola_store::StoreError::IncompatibleSchema(_)),
        "expected StoreError::IncompatibleSchema for legacy v1 DB, got: {v1_err:?}"
    );
    assert!(
        v1_db_path.is_file(),
        "Store::open must NEVER delete a rejected legacy v1 database"
    );
    assert_eq!(
        std::fs::read(&v1_db_path).expect("read legacy v1 after rejection"),
        v1_before,
        "Store::open must NEVER mutate a rejected legacy v1 database"
    );

    // 3. Corrupted / non-SQLite database file MUST also be rejected without deletion or mutation.
    let corrupt_db_path = tmp.path().join("corrupt.db");
    let corrupt_bytes = b"not-a-valid-sqlite3-database-header-sentinel".to_vec();
    std::fs::write(&corrupt_db_path, &corrupt_bytes).expect("write corrupt db");
    assert!(
        nola_store::Store::open(&corrupt_db_path).is_err(),
        "Store::open MUST reject corrupted non-SQLite database"
    );
    assert_eq!(
        std::fs::read(&corrupt_db_path).expect("read corrupt db after rejection"),
        corrupt_bytes,
        "Store::open must NEVER delete or overwrite a corrupted database file"
    );
}

#[test]
fn real_chatgpt_plan_status_daemon_command_signed_out_and_no_secret_leak() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("chatgpt-plan-e2e.db");
    let vault_path = tmp.path().join("chatgpt-plan-e2e.vault.json");
    let ws_dir = tmp.path().join("workspace");
    let home_dir = tmp.path().join("home");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&home_dir).unwrap();

    let store = nola_store::Store::open(&db_path).expect("open real Store");
    nola_app::config::bind_store_vault_path(&store, &vault_path).expect("bind store vault path");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws_dir, Some(home_dir));

    let status = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "chatgpt_plan_status",
        &json!({}),
    )
    .expect("dispatch chatgpt_plan_status");

    assert_eq!(
        status["state"].as_str(),
        Some("signed_out"),
        "fresh store must report signed_out: {status}"
    );
    assert!(
        status["account"].is_null(),
        "signed_out status must have null account: {status}"
    );
    assert!(
        status["models"].as_array().is_some_and(|m| m.is_empty()),
        "signed_out status must have empty models: {status}"
    );
    assert_no_secret_keys_in_json(&status, "daemon chatgpt_plan_status");

    // Verify disconnect action on an already signed-out store succeeds cleanly and leaks no secrets.
    let disconnected = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "chatgpt_plan_action",
        &json!({ "action": "disconnect" }),
    )
    .expect("dispatch chatgpt_plan_action disconnect");
    assert_eq!(disconnected["state"].as_str(), Some("signed_out"));
    assert_no_secret_keys_in_json(&disconnected, "daemon chatgpt_plan_action disconnect");
}

#[cfg(target_os = "macos")]
#[test]
fn real_seatbelt_sandbox_protects_git_hooks_and_config_under_cautious() {
    if !nola_tools::sandbox::probe_seatbelt_available() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("repo-ws");
    let git_hooks = ws.join(".git/hooks");
    let git_config = ws.join(".git/config");
    let isolated_tmp = tmp.path().join("NolaTemporary");
    std::fs::create_dir_all(&git_hooks).unwrap();
    std::fs::create_dir_all(&isolated_tmp).unwrap();
    let original_config = "[core]\n\trepositoryformatversion = 0\n";
    std::fs::write(&git_config, original_config).unwrap();

    let sbpl = nola_tools::sandbox::build_seatbelt_profile(
        &ws,
        nola_types::PermissionProfile::Cautious,
        false,
    )
    .expect("build cautious seatbelt profile");

    // 1. Ordinary file write inside the workspace MUST succeed.
    let allowed_file = ws.join("allowed.txt");
    let allowed_out = Command::new("/usr/bin/sandbox-exec")
        .env("TMPDIR", &isolated_tmp)
        .args([
            "-p",
            &sbpl,
            "/bin/bash",
            "-lc",
            &format!("printf 'ok' > '{}'", allowed_file.display()),
        ])
        .output()
        .expect("sandbox allowed write");
    assert!(
        allowed_out.status.success(),
        "ordinary workspace write should succeed in cautious seatbelt: {}",
        String::from_utf8_lossy(&allowed_out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&allowed_file).unwrap(), "ok");

    // 2. Writing a hook into `.git/hooks/pre-commit` MUST be blocked by Seatbelt under Cautious profile.
    let hook_path = git_hooks.join("pre-commit");
    let hook_out = Command::new("/usr/bin/sandbox-exec")
        .env("TMPDIR", &isolated_tmp)
        .args([
            "-p",
            &sbpl,
            "/bin/bash",
            "-lc",
            &format!("printf '#!/bin/sh\necho pwned\n' > '{}'", hook_path.display()),
        ])
        .output()
        .expect("sandbox git hook probe");
    assert!(
        !hook_out.status.success() && !hook_path.exists(),
        "Seatbelt under Cautious profile MUST block writing to .git/hooks/pre-commit"
    );

    // 3. Mutating `.git/config` MUST also be blocked by Seatbelt under Cautious profile.
    let config_out = Command::new("/usr/bin/sandbox-exec")
        .env("TMPDIR", &isolated_tmp)
        .args([
            "-p",
            &sbpl,
            "/bin/bash",
            "-lc",
            &format!("printf '[core]\n\tfsmonitor = evil\n' >> '{}'", git_config.display()),
        ])
        .output()
        .expect("sandbox git config probe");
    assert!(
        !config_out.status.success(),
        "Seatbelt under Cautious profile MUST block modifying .git/config"
    );
    assert_eq!(
        std::fs::read_to_string(&git_config).unwrap(),
        original_config,
        ".git/config contents must remain untouched after blocked write"
    );
}
