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

#[test]
fn real_all_subsystems_full_api_lifecycle_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("full-lifecycle-nola.db");
    let ws_dir = tmp.path().join("workspace");
    let notes_dir = ws_dir.join("notes");
    std::fs::create_dir_all(&notes_dir).unwrap();
    std::fs::write(
        ws_dir.join("README.md"),
        "# Nola Real Lifecycle Repo\ninitial line\n",
    )
    .unwrap();
    std::fs::write(
        notes_dir.join("handbook.md"),
        "# Handbook\nReal data source document for E2E.\n",
    )
    .unwrap();

    // Initialize a real Git repository and create a real dirty working tree for Git review tests.
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&ws_dir)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "e2e@nola.local"]);
    run_git(&["config", "user.name", "Nola E2E"]);
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "Initial commit"]);
    // Make real working-tree modifications + an untracked file.
    std::fs::write(
        ws_dir.join("README.md"),
        "# Nola Real Lifecycle Repo\ninitial line\nmodified in e2e\n",
    )
    .unwrap();
    std::fs::write(ws_dir.join("dirty_untracked.txt"), "untracked e2e change\n").unwrap();

    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let web_root = repo_root().join("apps/web");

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
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    let child = ChildGuard(cmd.spawn().expect("spawn live nola web"));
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
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(healthy, "nola web failed to become healthy at {base_url}");

    // -------------------------------------------------------------------------
    // 1. Conversations CRUD + runtime-snapshot + runtime-state
    // -------------------------------------------------------------------------
    let conv_created: Value = client
        .post(format!("{base_url}/api/chat/conversations"))
        .header("Origin", &base_url)
        .json(&json!({ "title": "Lifecycle Conversation" }))
        .send()
        .expect("POST /api/chat/conversations")
        .error_for_status()
        .expect("POST /api/chat/conversations status")
        .json()
        .expect("parse conversation");
    let conv_id = conv_created["id"]
        .as_str()
        .or_else(|| conv_created["conversation"]["id"].as_str())
        .or_else(|| conv_created["session"]["id"].as_str())
        .unwrap_or_else(|| panic!("missing conv id: {conv_created}"))
        .to_string();

    let conv_list: Value = client
        .get(format!("{base_url}/api/chat/conversations"))
        .send()
        .expect("GET /api/chat/conversations")
        .error_for_status()
        .expect("GET conversations status")
        .json()
        .expect("parse conversations");
    let conv_items = conv_list["conversations"]
        .as_array()
        .or_else(|| conv_list["sessions"].as_array())
        .or_else(|| conv_list.as_array())
        .expect("conversations array");
    assert!(
        conv_items.iter().any(|c| c["id"].as_str() == Some(conv_id.as_str())),
        "created conversation {conv_id} not found in list: {conv_list}"
    );

    client
        .patch(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-state"))
        .header("Origin", &base_url)
        .json(&json!({
            "permission_profile": "allow_all",
            "plan_mode": true,
            "reasoning_effort": "high",
            "draft_text": "persist me across reload"
        }))
        .send()
        .expect("PATCH runtime-state")
        .error_for_status()
        .expect("PATCH runtime-state status");

    let snap: Value = client
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/runtime-snapshot"))
        .send()
        .expect("GET runtime-snapshot")
        .error_for_status()
        .expect("GET runtime-snapshot status")
        .json()
        .expect("parse snapshot");
    assert_eq!(snap["schema_version"].as_u64(), Some(1));
    let ctrl = if snap["control"].is_object() {
        &snap["control"]
    } else {
        &snap["control_state"]
    };
    assert_eq!(ctrl["permission_profile"].as_str(), Some("allow_all"));
    assert_eq!(ctrl["plan_mode"].as_bool(), Some(true));
    assert_eq!(ctrl["reasoning_effort"].as_str(), Some("high"));
    assert_eq!(ctrl["draft_text"].as_str(), Some("persist me across reload"));

    let del_conv = client
        .delete(format!("{base_url}/api/chat/conversations/{conv_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE conversation");
    assert!(
        del_conv.status().is_success(),
        "DELETE conversation failed: {}",
        del_conv.status()
    );

    // -------------------------------------------------------------------------
    // 2. Security Policy (GET / PATCH / strict validation / rule revocation)
    // -------------------------------------------------------------------------
    let sec_get: Value = client
        .get(format!("{base_url}/api/security/policy"))
        .send()
        .expect("GET /api/security/policy")
        .error_for_status()
        .expect("GET security policy status")
        .json()
        .expect("parse security policy");
    assert!(sec_get.is_object(), "security policy must be JSON object: {sec_get}");

    let sec_patch: Value = client
        .patch(format!("{base_url}/api/security/policy"))
        .header("Origin", &base_url)
        .json(&json!({
            "default_permission_profile": "cautious",
            "auto_recall_memory_default": false
        }))
        .send()
        .expect("PATCH /api/security/policy")
        .error_for_status()
        .expect("PATCH security policy status")
        .json()
        .expect("parse patched security policy");
    assert_eq!(
        sec_patch.pointer("/tool_policy/default_permission_profile").and_then(Value::as_str),
        Some("cautious"),
        "security policy profile not updated: {sec_patch}"
    );
    assert_eq!(
        sec_patch.pointer("/data_boundary/auto_recall_memory_default").and_then(Value::as_bool),
        Some(false),
        "auto_recall_memory_default not updated: {sec_patch}"
    );

    let sec_bad = client
        .patch(format!("{base_url}/api/security/policy"))
        .header("Origin", &base_url)
        .json(&json!({ "default_permission_profile": "invalid_mode_xyz" }))
        .send()
        .expect("PATCH invalid security policy");
    assert_eq!(sec_bad.status().as_u16(), 400);

    let sec_revoke = client
        .delete(format!("{base_url}/api/security/policy/rules"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/security/policy/rules");
    assert!(
        sec_revoke.status().is_success(),
        "DELETE security policy rules failed: {}",
        sec_revoke.status()
    );

    // -------------------------------------------------------------------------
    // 3. Memory CRUD & FTS5 search
    // -------------------------------------------------------------------------
    let mem_created: Value = client
        .post(format!("{base_url}/api/memory"))
        .header("Origin", &base_url)
        .json(&json!({
            "scope": "global",
            "kind": "preference",
            "summary": "E2E Quantum Memory Token",
            "content": "Prefer deterministic verification token qz9917x",
            "tags": ["e2e", "verification"]
        }))
        .send()
        .expect("POST /api/memory")
        .error_for_status()
        .expect("POST /api/memory status")
        .json()
        .expect("parse memory create");
    let mem_id = mem_created["item"]["id"]
        .as_str()
        .or_else(|| mem_created["record"]["id"].as_str())
        .unwrap_or_else(|| panic!("missing memory id: {mem_created}"))
        .to_string();

    let mem_search: Value = client
        .get(format!("{base_url}/api/memory?q=qz9917x"))
        .send()
        .expect("GET /api/memory?q=qz9917x")
        .error_for_status()
        .expect("GET /api/memory status")
        .json()
        .expect("parse memory search");
    let mem_items = mem_search["items"].as_array().expect("memory items array");
    assert!(
        mem_items.iter().any(|m| m["id"].as_str() == Some(mem_id.as_str())),
        "created memory {mem_id} not found in FTS5 search: {mem_search}"
    );

    let mem_del: Value = client
        .delete(format!("{base_url}/api/memory/{mem_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/memory/{id}")
        .error_for_status()
        .expect("DELETE /api/memory status")
        .json()
        .expect("parse memory delete");
    assert_eq!(mem_del["deleted"].as_bool(), Some(true));

    // -------------------------------------------------------------------------
    // 4. Data Sources CRUD
    // -------------------------------------------------------------------------
    let ds_created: Value = client
        .post(format!("{base_url}/api/data-sources"))
        .header("Origin", &base_url)
        .json(&json!({
            "name": "E2E Notes Folder",
            "kind": "local_dir",
            "path": notes_dir.to_string_lossy(),
            "enabled": true
        }))
        .send()
        .expect("POST /api/data-sources")
        .error_for_status()
        .expect("POST /api/data-sources status")
        .json()
        .expect("parse data source create");
    let ds_id = ds_created["source"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing data source id: {ds_created}"))
        .to_string();

    let ds_list: Value = client
        .get(format!("{base_url}/api/data-sources"))
        .send()
        .expect("GET /api/data-sources")
        .error_for_status()
        .expect("GET /api/data-sources status")
        .json()
        .expect("parse data sources");
    let ds_items = ds_list["data_sources"].as_array().expect("data_sources array");
    assert!(
        ds_items.iter().any(|d| d["id"].as_str() == Some(ds_id.as_str())),
        "created data source {ds_id} not found: {ds_list}"
    );

    client
        .patch(format!("{base_url}/api/data-sources/{ds_id}"))
        .header("Origin", &base_url)
        .json(&json!({ "name": "E2E Notes Folder Updated" }))
        .send()
        .expect("PATCH /api/data-sources/{id}")
        .error_for_status()
        .expect("PATCH data source status");

    let ds_del: Value = client
        .delete(format!("{base_url}/api/data-sources/{ds_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/data-sources/{id}")
        .error_for_status()
        .expect("DELETE data source status")
        .json()
        .expect("parse data source delete");
    assert_eq!(ds_del["deleted"].as_bool(), Some(true));

    // -------------------------------------------------------------------------
    // 5. Capabilities: Skills, MCP Servers, Experts & Agent Rooms
    // -------------------------------------------------------------------------
    let skills_resp = client
        .get(format!("{base_url}/api/skills"))
        .send()
        .expect("GET /api/skills");
    assert!(skills_resp.status().is_success(), "GET /api/skills failed");

    let mcp_created: Value = client
        .post(format!("{base_url}/api/mcp"))
        .header("Origin", &base_url)
        .json(&json!({
            "name": "E2E Local MCP",
            "transport": "stdio",
            "command": "/usr/bin/true",
            "args": [],
            "enabled": false
        }))
        .send()
        .expect("POST /api/mcp")
        .error_for_status()
        .expect("POST /api/mcp status")
        .json()
        .expect("parse mcp create");
    let mcp_id = mcp_created["server"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing mcp server id: {mcp_created}"))
        .to_string();

    let mcp_list: Value = client
        .get(format!("{base_url}/api/mcp"))
        .send()
        .expect("GET /api/mcp")
        .error_for_status()
        .expect("GET /api/mcp status")
        .json()
        .expect("parse mcp list");
    assert!(
        mcp_list["servers"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|s| s["id"].as_str() == Some(mcp_id.as_str()))),
        "created MCP server {mcp_id} missing from list: {mcp_list}"
    );

    let mcp_del: Value = client
        .delete(format!("{base_url}/api/mcp/{mcp_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/mcp/{id}")
        .error_for_status()
        .expect("DELETE /api/mcp status")
        .json()
        .expect("parse mcp delete");
    assert_eq!(mcp_del["deleted"].as_bool(), Some(true));

    // Experts & Agent Rooms
    let expert_created: Value = client
        .post(format!("{base_url}/api/agent-rooms"))
        .header("Origin", &base_url)
        .json(&json!({
            "type": "create_expert",
            "name": "E2E Architect",
            "role": "architect",
            "instructions": "Review system architecture thoroughly."
        }))
        .send()
        .expect("POST /api/agent-rooms create_expert")
        .error_for_status()
        .expect("create_expert status")
        .json()
        .expect("parse create_expert");
    let expert_id = expert_created["item"]["id"]
        .as_str()
        .or_else(|| expert_created["result"]["expert"]["id"].as_str())
        .unwrap_or_else(|| panic!("missing expert id: {expert_created}"))
        .to_string();

    let room_created: Value = client
        .post(format!("{base_url}/api/agent-rooms"))
        .header("Origin", &base_url)
        .json(&json!({
            "type": "create_room",
            "title": "E2E Design Room",
            "member_ids": [expert_id]
        }))
        .send()
        .expect("POST /api/agent-rooms create_room")
        .error_for_status()
        .expect("create_room status")
        .json()
        .expect("parse create_room");
    let room_id = room_created["item"]["id"]
        .as_str()
        .or_else(|| room_created["result"]["room"]["id"].as_str())
        .unwrap_or_else(|| panic!("missing room id: {room_created}"))
        .to_string();

    let rooms_get: Value = client
        .get(format!("{base_url}/api/agent-rooms"))
        .send()
        .expect("GET /api/agent-rooms")
        .error_for_status()
        .expect("GET /api/agent-rooms status")
        .json()
        .expect("parse agent-rooms");
    assert!(
        rooms_get["experts"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|e| e["id"].as_str() == Some(expert_id.as_str()))),
        "created expert {expert_id} missing: {rooms_get}"
    );
    assert!(
        rooms_get["rooms"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|r| r["id"].as_str() == Some(room_id.as_str()))),
        "created room {room_id} missing: {rooms_get}"
    );

    client
        .delete(format!("{base_url}/api/agent-rooms/{room_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/agent-rooms/{id}")
        .error_for_status()
        .expect("DELETE room status");
    client
        .delete(format!("{base_url}/api/agent-rooms/experts/{expert_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/agent-rooms/experts/{id}")
        .error_for_status()
        .expect("DELETE expert status");

    // -------------------------------------------------------------------------
    // 6. Activity: Goals & Automations
    // -------------------------------------------------------------------------
    let goal_created: Value = client
        .post(format!("{base_url}/api/goals"))
        .header("Origin", &base_url)
        .json(&json!({
            "title": "E2E Ship Verification",
            "description": "Verify all subsystems end-to-end",
            "status": "active"
        }))
        .send()
        .expect("POST /api/goals")
        .error_for_status()
        .expect("POST /api/goals status")
        .json()
        .expect("parse goal create");
    let goal_id = goal_created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing goal id: {goal_created}"))
        .to_string();

    let goals_list: Value = client
        .get(format!("{base_url}/api/goals"))
        .send()
        .expect("GET /api/goals")
        .error_for_status()
        .expect("GET /api/goals status")
        .json()
        .expect("parse goals");
    assert!(
        goals_list["goals"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|g| g["id"].as_str() == Some(goal_id.as_str()))),
        "created goal {goal_id} missing from list: {goals_list}"
    );

    let auto_created: Value = client
        .post(format!("{base_url}/api/scheduled-actions"))
        .header("Origin", &base_url)
        .json(&json!({
            "name": "E2E Nightly Digest",
            "prompt": "Summarize workspace status",
            "schedule": "0 9 * * *",
            "enabled": false
        }))
        .send()
        .expect("POST /api/scheduled-actions")
        .error_for_status()
        .expect("POST /api/scheduled-actions status")
        .json()
        .expect("parse automation create");
    let auto_id = auto_created["action"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing automation id: {auto_created}"))
        .to_string();

    let auto_list: Value = client
        .get(format!("{base_url}/api/automations"))
        .send()
        .expect("GET /api/automations")
        .error_for_status()
        .expect("GET /api/automations status")
        .json()
        .expect("parse automations");
    assert!(
        auto_list["automations"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|a| a["id"].as_str() == Some(auto_id.as_str()))),
        "created automation {auto_id} missing from list: {auto_list}"
    );

    // -------------------------------------------------------------------------
    // 7. Workspace Git Review against real dirty Git repo
    // -------------------------------------------------------------------------
    let diff_json: Value = client
        .get(format!("{base_url}/api/workspace/diff"))
        .send()
        .expect("GET /api/workspace/diff")
        .error_for_status()
        .expect("GET /api/workspace/diff status")
        .json()
        .expect("parse workspace diff");
    let diff_str = diff_json.to_string();
    assert!(
        diff_str.contains("README.md") || diff_str.contains("dirty_untracked.txt"),
        "workspace Git review must report real dirty files from Git repo: {diff_json}"
    );

    let wt_resp = client
        .get(format!("{base_url}/api/workspace/worktrees"))
        .send()
        .expect("GET /api/workspace/worktrees");
    assert!(wt_resp.status().is_success());

    let cp_resp = client
        .get(format!("{base_url}/api/workspace/checkpoints"))
        .send()
        .expect("GET /api/workspace/checkpoints");
    assert!(cp_resp.status().is_success());

    // -------------------------------------------------------------------------
    // 8. Local Models & Execution Backends
    // -------------------------------------------------------------------------
    let lm_resp = client
        .get(format!("{base_url}/api/local-models"))
        .send()
        .expect("GET /api/local-models");
    assert!(lm_resp.status().is_success());

    let lm_engine: Value = client
        .get(format!("{base_url}/api/local-models/engine-status"))
        .send()
        .expect("GET /api/local-models/engine-status")
        .error_for_status()
        .expect("GET engine-status")
        .json()
        .expect("parse engine-status");
    assert!(lm_engine.is_object(), "engine-status must return JSON object: {lm_engine}");

    let lm_hw: Value = client
        .get(format!("{base_url}/api/local-models/hardware"))
        .send()
        .expect("GET /api/local-models/hardware")
        .error_for_status()
        .expect("GET hardware")
        .json()
        .expect("parse hardware");
    assert!(lm_hw.is_object(), "hardware must return JSON object: {lm_hw}");

    let eb_usage: Value = client
        .get(format!("{base_url}/api/execution-backends/usage"))
        .send()
        .expect("GET /api/execution-backends/usage")
        .error_for_status()
        .expect("GET execution-backends/usage")
        .json()
        .expect("parse execution-backends/usage");
    assert!(
        eb_usage.is_object(),
        "execution-backends/usage must return JSON object: {eb_usage}"
    );

    drop(child);
}

/// Real-scenario E2E for the packaged CLI distribution layout (`<bundle>/nola` +
/// `<bundle>/web/app/static/ui/index.html`) invoked as `./nola web` WITHOUT `--web-root`.
/// Prevents the v0.0.5 regression where `GET /` returned `404 Not Found`.
#[test]
fn real_packaged_cli_nola_web_without_web_root_flag_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bundle_dir = tmp.path().join("nola-bundle");
    let ui_dir = bundle_dir.join("web/app/static/ui");
    std::fs::create_dir_all(&ui_dir).expect("create packaged ui dir");

    let marker = "<!doctype html><html><body>Nola Packaged CLI Web UI E2E</body></html>";
    std::fs::write(ui_dir.join("index.html"), marker).expect("write packaged index.html");

    let bundled_bin = bundle_dir.join(if cfg!(windows) { "nola.exe" } else { "nola" });
    std::fs::copy(env!("CARGO_BIN_EXE_nola"), &bundled_bin).expect("copy nola binary into bundle");

    let db_path = tmp.path().join("packaged-web.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");

    let child = ChildGuard(
        Command::new(&bundled_bin)
            .args(["web", "--host", "127.0.0.1", "--port", &port.to_string()])
            .current_dir(&ws_dir)
            .env("NOLA_DB_PATH", &db_path)
            .env("NOLA_PROJECT_ROOT", &ws_dir)
            .env("NOLA_CLI_PROJECT_ROOT", &ws_dir)
            .env_remove("NOLA_WEB_ROOT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn bundled nola web without --web-root"),
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut healthy = false;
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(format!("{base_url}/api/health")).send() {
            if resp.status().is_success() {
                healthy = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(healthy, "bundled nola web failed to become healthy on {base_url}");

    for path in ["/", "/chat"] {
        let resp = client
            .get(format!("{base_url}{path}"))
            .send()
            .expect("GET packaged web route");
        assert_eq!(
            resp.status().as_u16(),
            200,
            "packaged `./nola web` without --web-root must serve HTTP 200 on {path}"
        );
        let body = resp.text().expect("read response body");
        assert!(
            body.contains("Nola Packaged CLI Web UI E2E"),
            "expected packaged index.html content on {path}, got: {body}"
        );
    }

    drop(child);
}

/// Real-scenario E2E for CLI TUI `--resume`: when a newer 0-message "New Conversation"
/// shell exists in the same workspace (e.g. created by opening Web UI), `nola --resume`
/// MUST skip the empty shell and resume the latest non-empty conversation with its history.
#[test]
fn real_cli_tui_resume_prefers_non_empty_session_over_empty_shell_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("tui-resume-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().to_string();

    let store = nola_store::Store::open(&db_path).expect("open v2 store");

    // 1. Create an older session WITH real conversation history.
    let real_sid = "11111111-2222-3333-4444-555555555555";
    store
        .upsert_session(&nola_types::Session {
            id: real_sid.to_string(),
            title: "Real History Session".to_string(),
            workspace_root: ws_str.clone(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_001_000,
            updated_at_ms: 1_700_000_001_000,
        })
        .expect("create real session");
    store
        .set_kv(
            &format!("session_state:{real_sid}"),
            &json!({
                "history": [
                    { "role": "user", "content": "Remember secret token ALPHA-99", "media": [] },
                    { "role": "assistant", "content": "Got it, secret token ALPHA-99 noted.", "reasoning": null, "tool_calls": [] }
                ]
            }),
        )
        .expect("persist session_state history");

    // 2. Create a newer EMPTY "New Conversation" shell in the exact same workspace.
    let empty_sid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    store
        .upsert_session(&nola_types::Session {
            id: empty_sid.to_string(),
            title: "New Conversation".to_string(),
            workspace_root: ws_str.clone(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_009_000,
            updated_at_ms: 1_700_000_009_000,
        })
        .expect("create empty shell session");
    drop(store);

    // 3. Run the real compiled `nola tui --resume` binary in non-interactive pipe mode.
    let mut child = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["tui", "--resume", "--lang", "zh-Hans"])
        .current_dir(&ws_dir)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_PROJECT_ROOT", &ws_dir)
        .env("NOLA_CLI_PROJECT_ROOT", &ws_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nola tui --resume");

    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "/status").expect("write /status");
        writeln!(stdin, "/quit").expect("write /quit");
    }

    let output = child.wait_with_output().expect("wait nola --resume");
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("11111111"),
        "nola --resume must select non-empty session 11111111 instead of empty shell aaaaaaaa; output:\n{combined}"
    );
    assert!(
        !combined.contains("aaaaaaaa"),
        "nola --resume must NOT resume the 0-message empty shell aaaaaaaa; output:\n{combined}"
    );
    assert!(
        combined.contains("ALPHA-99") || combined.contains("已加载最近消息"),
        "nola --resume must reconstruct and display persisted history; output:\n{combined}"
    );
}

/// Real-scenario E2E verifying the streamlined CLI entry point:
/// - Direct prompts via positional args (`nola hweb`, `nola "hello"`), `--prompt`, or piped stdin
///   MUST be rejected (never silently firing an LLM call or creating a session).
/// - Removed top-level shortcut subcommands (`mcp`, `skills`, `goal`, `room`, `wiki`, `resume`)
///   MUST be rejected as unknown commands.
/// - `nola --help` MUST stay minimal and must NOT advertise `[prompt]` or removed shortcuts.
#[test]
fn real_cli_rejects_direct_prompts_and_removed_shortcut_commands_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("cli-guardrails.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    // 1. Verify streamlined `nola --help` output.
    let help_out = Command::new(env!("CARGO_BIN_EXE_nola"))
        .arg("--help")
        .env("NOLA_DB_PATH", &db_path)
        .output()
        .expect("run nola --help");
    assert!(help_out.status.success());
    let help_text = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_text.contains("nola web") && help_text.contains("nola config"));
    for forbidden in ["[prompt]", "nola mcp", "nola skills", "nola goal", "nola room", "nola wiki", "nola resume"] {
        assert!(
            !help_text.contains(forbidden),
            "streamlined nola --help must not advertise '{forbidden}'; got:\n{help_text}"
        );
    }

    // 2. Direct positional prompts & removed shortcuts must fail cleanly.
    for args in [
        vec!["hweb"],
        vec!["你好"],
        vec!["--prompt", "hello"],
        vec!["mcp", "list"],
        vec!["skills", "list"],
        vec!["goal", "list"],
        vec!["room", "list"],
        vec!["wiki"],
        vec!["resume"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(&args)
            .current_dir(&ws_dir)
            .env("NOLA_DB_PATH", &db_path)
            .stdin(Stdio::null())
            .output()
            .expect("spawn nola");
        assert!(
            !out.status.success(),
            "expected non-zero exit for disallowed CLI args {args:?}; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 3. Piped stdin without TTY must NOT send a prompt.
    let mut piped = Command::new(env!("CARGO_BIN_EXE_nola"))
        .current_dir(&ws_dir)
        .env("NOLA_DB_PATH", &db_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn piped nola");
    {
        use std::io::Write;
        writeln!(piped.stdin.take().unwrap(), "do not send this prompt").unwrap();
    }
    let piped_out = piped.wait_with_output().expect("wait piped nola");
    assert!(
        !piped_out.status.success(),
        "piped stdin to `nola` must be rejected rather than firing an LLM turn"
    );

    // 4. Verify zero sessions were created by any of the rejected invocations.
    if db_path.exists() {
        let store = nola_store::Store::open(&db_path).expect("open store");
        let sessions = store.list_sessions(50).expect("list sessions");
        assert!(
            sessions.is_empty(),
            "rejected CLI prompts must not create sessions, found: {sessions:?}"
        );
    }
}

/// Real-scenario E2E verifying `nola config`:
/// - `nola config init` and `nola config example` emit a commented-out JSONC template
///   with `gpt-6.2-sol` as the example model (zero active connections until configured).
/// - `nola config check` clearly rejects the unconfigured commented template.
/// - `nola config` with no model configured interactively guides the user (localized),
///   persists the model to `~/.nola/config.jsonc` + SQLite/Vault without leaking plaintext
///   API keys into `config.jsonc`, and subsequent `nola config` reports `valid: true`.
#[test]
fn real_cli_config_init_commented_template_and_interactive_wizard_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = tmp.path().join("home");
    let ws_dir = tmp.path().join("workspace");
    let db_path = fake_home.join(".nola/nola-v2.db");
    let vault_path = fake_home.join(".nola/vault.json");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    // 1. `nola config init` creates commented-out template with `gpt-6.2-sol` and zero active models.
    let init_out = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["config", "init"])
        .current_dir(&ws_dir)
        .env("NOLA_HOME", &fake_home)
        .env("HOME", &fake_home)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_VAULT_PATH", &vault_path)
        .stdin(Stdio::null())
        .output()
        .expect("run nola config init");
    assert!(
        init_out.status.success(),
        "nola config init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    let init_cfg_path = ws_dir.join(".nola/config.jsonc");
    let init_raw = std::fs::read_to_string(&init_cfg_path).expect("read initialized config.jsonc");
    assert!(
        init_raw.contains("gpt-6.2-sol"),
        "initialized template must use gpt-6.2-sol as example model:\n{init_raw}"
    );
    let stripped = nola_app::config::strip_jsonc(&init_raw);
    let parsed = nola_app::config::parse_applied_config_json(&stripped)
        .expect("commented template must still parse as valid JSONC");
    assert!(
        parsed.llm.connections.is_empty() && parsed.llm.default_model.is_none(),
        "initialized template must keep example model commented out (no active model), got: {parsed:?}"
    );

    // 2. `nola config check` on the fresh commented template reports no active model.
    let check_out = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["config", "check", init_cfg_path.to_str().unwrap()])
        .current_dir(&ws_dir)
        .env("NOLA_HOME", &fake_home)
        .env("HOME", &fake_home)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_VAULT_PATH", &vault_path)
        .stdin(Stdio::null())
        .output()
        .expect("run nola config check");
    assert!(!check_out.status.success());
    let check_err = String::from_utf8_lossy(&check_out.stderr);
    assert!(
        check_err.contains("no active model configured"),
        "expected clear unconfigured message, got: {check_err}"
    );

    // 3. `nola config` with no model runs the interactive setup wizard (verified in zh-Hans).
    let secret_key = ["sk", "test", "wizard", "fixture", "987654"].join("-");
    let mut wizard = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["--lang", "zh-Hans", "config"])
        .current_dir(&ws_dir)
        .env("NOLA_HOME", &fake_home)
        .env("HOME", &fake_home)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_VAULT_PATH", &vault_path)
        .env("NOLA_FORCE_INTERACTIVE_CONFIG", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn interactive nola config");
    {
        use std::io::Write;
        let mut stdin = wizard.stdin.take().unwrap();
        // 1: OpenAI preset, Enter: default endpoint, Enter: default gpt-6.2-sol, literal API key
        writeln!(stdin, "1").unwrap();
        writeln!(stdin).unwrap();
        writeln!(stdin).unwrap();
        writeln!(stdin, "{secret_key}").unwrap();
    }
    let wizard_out = wizard.wait_with_output().expect("wait wizard");
    let wizard_stdout = String::from_utf8_lossy(&wizard_out.stdout);
    let wizard_stderr = String::from_utf8_lossy(&wizard_out.stderr);
    assert!(
        wizard_out.status.success(),
        "interactive nola config wizard failed:\nstdout={wizard_stdout}\nstderr={wizard_stderr}"
    );
    assert!(
        wizard_stdout.contains("当前尚未配置模型") && wizard_stdout.contains("gpt-6.2-sol"),
        "wizard must display localized zh-Hans guidance and gpt-6.2-sol:\n{wizard_stdout}"
    );

    // 4. Verify `~/.nola/config.jsonc` was written with gpt-6.2-sol and ZERO plaintext secret,
    //    while the store+Vault hydrated config has the real secret.
    let home_cfg_path = fake_home.join(".nola/config.jsonc");
    let home_cfg_raw = std::fs::read_to_string(&home_cfg_path).expect("read home config.jsonc");
    assert!(home_cfg_raw.contains("gpt-6.2-sol"));
    assert!(
        !home_cfg_raw.contains(&secret_key),
        "plaintext API key must NEVER be written into config.jsonc"
    );

    let store = nola_store::Store::open(&db_path).expect("open store");
    let active = nola_app::config::load_active_config(&store);
    assert_eq!(
        active.llm.default_model.as_ref().map(|m| m.model.as_str()),
        Some("gpt-6.2-sol")
    );
    assert_eq!(
        active.llm.connections[0].api_key.as_deref(),
        Some(secret_key.as_str()),
        "Vault must hydrate the saved secret key"
    );

    // 5. Subsequent `nola config` now detects the active model and exits 0 without re-prompting.
    let after_out = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["config"])
        .current_dir(&ws_dir)
        .env("NOLA_HOME", &fake_home)
        .env("HOME", &fake_home)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_VAULT_PATH", &vault_path)
        .stdin(Stdio::null())
        .output()
        .expect("run nola config after wizard");
    assert!(
        after_out.status.success(),
        "nola config after setup failed: {}",
        String::from_utf8_lossy(&after_out.stderr)
    );
    let after_json: serde_json::Value =
        serde_json::from_slice(&after_out.stdout).expect("parse nola config json");
    assert_eq!(after_json["valid"], serde_json::json!(true));
    assert_eq!(after_json["default_model"]["model"], serde_json::json!("gpt-6.2-sol"));
}

/// Real-scenario E2E verifying expanded DataSources (`sqlite`, `git`) and expanded Automations
/// (`custom_cron`, `manual`, and `POST /api/automations/{id}/trigger`).
#[test]
fn real_expanded_data_sources_sqlite_git_and_automations_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("nola-ds-auto.db");
    let store = nola_store::Store::open(&db_path).expect("open store");

    // 1. Real SQLite database DataSource: probe + FTS5 RAG index + search.
    let sample_sqlite = tmp.path().join("sales.sqlite");
    {
        let out = Command::new("python3")
            .args([
                "-c",
                "import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); c.executescript(\"CREATE TABLE quarterly_metrics (id INTEGER PRIMARY KEY, region TEXT, notes TEXT); INSERT INTO quarterly_metrics (region, notes) VALUES ('APAC', 'NolaX99RevenueGrowth');\"); c.commit(); c.close()",
                sample_sqlite.to_str().unwrap(),
            ])
            .output()
            .expect("seed sample sqlite via python3");
        assert!(out.status.success(), "seed sqlite failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let sqlite_rec = serde_json::json!({
        "id": "ds-sqlite-1",
        "name": "Sales DB",
        "kind": "sqlite",
        "location": sample_sqlite.display().to_string(),
        "metadata": {},
        "usage_count": 0,
        "updated_at_ms": 1
    });
    let sqlite_probe = nola_modules::data_sources::test_data_source_connection(&sqlite_rec);
    assert_eq!(sqlite_probe["ok"], serde_json::json!(true), "sqlite probe failed: {sqlite_probe}");
    assert_eq!(sqlite_probe["tableCount"], serde_json::json!(1));
    store
        .put_module_record(nola_modules::data_sources::KIND_DATA_SOURCE, "ds-sqlite-1", &sqlite_rec)
        .expect("save sqlite ds");
    let sqlite_chunks = nola_modules::data_sources::index_data_source(&store, "ds-sqlite-1")
        .expect("index sqlite ds");
    assert!(sqlite_chunks >= 1, "expected indexed sqlite chunks");
    let sqlite_hits = store
        .search_doc_chunks(Some(&["ds-sqlite-1".to_string()]), "NolaX99RevenueGrowth", 5)
        .expect("search sqlite chunks");
    assert!(!sqlite_hits.is_empty(), "FTS5 search must find indexed SQLite row");

    // 2. Real Git repository DataSource: probe + FTS5 RAG index + commit history search.
    let repo_dir = tmp.path().join("sample-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "e2e@nola.local"]);
    run_git(&["config", "user.name", "Nola E2E"]);
    std::fs::write(repo_dir.join("README.md"), "# Sample Repo\nArchitecture overview.\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "feat: launch QuantumFlux88Engine"]);

    let git_rec = serde_json::json!({
        "id": "ds-git-1",
        "name": "Sample Repo",
        "kind": "git",
        "location": repo_dir.display().to_string(),
        "metadata": {},
        "usage_count": 0,
        "updated_at_ms": 1
    });
    let git_probe = nola_modules::data_sources::test_data_source_connection(&git_rec);
    assert_eq!(git_probe["ok"], serde_json::json!(true), "git probe failed: {git_probe}");
    store
        .put_module_record(nola_modules::data_sources::KIND_DATA_SOURCE, "ds-git-1", &git_rec)
        .expect("save git ds");
    let git_chunks = nola_modules::data_sources::index_data_source(&store, "ds-git-1")
        .expect("index git ds");
    assert!(git_chunks >= 2, "expected README + git-history.md chunks");
    let git_hits = store
        .search_doc_chunks(Some(&["ds-git-1".to_string()]), "QuantumFlux88Engine", 5)
        .expect("search git history chunks");
    assert!(!git_hits.is_empty(), "FTS5 search must find indexed Git commit history");

    // 3. Expanded Automation schedules: `manual` (empty cron) and `custom_cron` (5-field cron).
    let manual_auto = nola_modules::scheduler::parse_automation_value(
        &serde_json::json!({
            "id": "auto-manual-1",
            "name": "On-Demand Task",
            "frequency": "manual",
            "prompt": "Run check"
        }),
        tmp.path(),
    )
    .expect("parse manual automation");
    assert!(manual_auto.schedule.is_empty(), "manual automation must have empty cron schedule");

    let custom_auto = nola_modules::scheduler::parse_automation_value(
        &serde_json::json!({
            "id": "auto-cron-1",
            "name": "Custom Cron Task",
            "frequency": "custom_cron",
            "cron": "15 */2 * * 1-5",
            "prompt": "Run check"
        }),
        tmp.path(),
    )
    .expect("parse custom_cron automation");
    assert_eq!(custom_auto.schedule, "15 */2 * * 1-5");
    assert!(nola_modules::scheduler::valid_cron_expression(&custom_auto.schedule));
}

/// Real-scenario E2E verifying the Muse-style IMAP/Gmail Email DataSource connector:
/// - Connects over a real TCP socket to an IMAP4rev1 server (`LOGIN` -> `EXAMINE` -> `FETCH BODY.PEEK` -> `LOGOUT`).
/// - Stores credentials strictly in encrypted Vault (`data_source_secret:<id>`).
/// - Indexes normal email content into FTS5 RAG (`MuseImapConnector77` searchable).
/// - Hard-blocks OTP verification codes (`849201`) and password-reset links (`supersecret999`)
///   so zero sensitive auth secrets enter FTS5 or LLM context.
#[test]
fn real_imap_email_connector_and_muse_otp_security_filter_e2e() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    let presets = nola_modules::imap_source::builtin_connector_presets();
    let presets_arr = presets.as_array().expect("presets array");
    assert!(
        presets_arr
            .iter()
            .any(|p| p["id"] == "gmail_imap" && p["host"] == "imap.gmail.com:993"),
        "builtin connector presets must include Gmail IMAP preset"
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock IMAP server");
    let port = listener.local_addr().unwrap().port();

    // Serve 2 sequential connections (1: probe, 2: index)
    let server_handle = std::thread::spawn(move || {
        let emails: [(&str, &str); 3] = [
            (
                "From: alice@example.com\r\nTo: me@gmail.com\r\nSubject: Q4 Nola Roadmap\r\nDate: Thu, 10 Dec 2026 10:00:00 +0800\r\nMessage-ID: <m1@example.com>\r\n",
                "Hi team, we will launch MuseImapConnector77 next week with full local RAG.",
            ),
            (
                "From: noreply@accounts.google.com\r\nTo: me@gmail.com\r\nSubject: Your Gmail verification code\r\nDate: Thu, 10 Dec 2026 10:05:00 +0800\r\nMessage-ID: <m2@google.com>\r\n",
                "Your one-time verification code is 849201. Do not share this code with anyone.",
            ),
            (
                "From: security@example.com\r\nTo: me@gmail.com\r\nSubject: Reset your password\r\nDate: Thu, 10 Dec 2026 10:10:00 +0800\r\nMessage-ID: <m3@example.com>\r\n",
                "Click https://example.com/reset-password?token=supersecret999 to reset your password.",
            ),
        ];

        for _ in 0..2 {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = writer.write_all(b"* OK Nola Real-Socket IMAP4rev1 Test Server Ready\r\n");
            let _ = writer.flush();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let trimmed = line.trim();
                let mut parts = trimmed.splitn(2, ' ');
                let tag = parts.next().unwrap_or("A000");
                let rest = parts.next().unwrap_or("");
                let upper = rest.to_ascii_uppercase();
                if upper.starts_with("LOGIN ") {
                    if rest.contains("me@gmail.com") && rest.contains("app-pass-xyz") {
                        let _ = write!(writer, "{tag} OK LOGIN completed\r\n");
                    } else {
                        let _ = write!(writer, "{tag} NO invalid credentials\r\n");
                    }
                } else if upper.starts_with("EXAMINE ") {
                    let _ = write!(writer, "* 3 EXISTS\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n");
                } else if upper.starts_with("FETCH ") {
                    let seq: usize = rest
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(1);
                    if let Some((hdr, body)) = emails.get(seq.saturating_sub(1)) {
                        if upper.contains("HEADER.FIELDS") {
                            let _ = write!(
                                writer,
                                "* {seq} FETCH (BODY[HEADER.FIELDS (FROM TO SUBJECT DATE MESSAGE-ID)] {{{}}}\r\n{hdr})\r\n{tag} OK FETCH completed\r\n",
                                hdr.len()
                            );
                        } else {
                            let _ = write!(
                                writer,
                                "* {seq} FETCH (BODY[TEXT]<0> {{{}}}\r\n{body})\r\n{tag} OK FETCH completed\r\n",
                                body.len()
                            );
                        }
                    } else {
                        let _ = write!(writer, "{tag} NO message not found\r\n");
                    }
                } else if upper.starts_with("LOGOUT") {
                    let _ = write!(writer, "* BYE logging out\r\n{tag} OK LOGOUT completed\r\n");
                    let _ = writer.flush();
                    break;
                } else {
                    let _ = write!(writer, "{tag} OK\r\n");
                }
                let _ = writer.flush();
                line.clear();
            }
        }
    });

    std::env::set_var("NOLA_ALLOW_TEST_IMAP_LOOPBACK", "1");

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("nola-imap.db");
    let vault_path = tmp.path().join("vault.json");
    let store = nola_store::Store::open(&db_path).expect("open store");
    nola_app::config::bind_store_vault_path(&store, &vault_path).expect("bind vault");

    let vault = nola_store::Vault::open(vault_path).expect("open vault");
    vault
        .set_secret(
            &nola_modules::data_sources::data_source_vault_key("ds-gmail-1"),
            "app-pass-xyz",
        )
        .expect("store imap app password in vault");

    let rec = serde_json::json!({
        "id": "ds-gmail-1",
        "name": "My Gmail",
        "kind": "imap",
        "location": format!("imap+test://127.0.0.1:{port}/INBOX"),
        "metadata": {
            "username": "me@gmail.com",
            "mailbox": "INBOX",
            "hasSecret": true
        },
        "usage_count": 0,
        "updated_at_ms": 1
    });

    // 1. Real IMAP probe
    let probe = nola_modules::data_sources::test_data_source_connection_with_secret(
        &rec,
        Some("app-pass-xyz"),
    );
    assert_eq!(probe["ok"], serde_json::json!(true), "IMAP probe failed: {probe}");
    assert_eq!(probe["messageCount"], serde_json::json!(3));

    // 2. Real IMAP index + Muse-style OTP / password-reset hard security filter
    store
        .put_module_record(
            nola_modules::data_sources::KIND_DATA_SOURCE,
            "ds-gmail-1",
            &rec,
        )
        .expect("save gmail ds");
    let chunks = nola_modules::data_sources::index_data_source(&store, "ds-gmail-1")
        .expect("index gmail ds");
    assert!(chunks >= 3, "expected at least 3 indexed email chunks, got {chunks}");

    // Normal project email MUST be searchable
    let normal_hits = store
        .search_doc_chunks(Some(&["ds-gmail-1".to_string()]), "MuseImapConnector77", 5)
        .expect("search normal email");
    assert!(!normal_hits.is_empty(), "normal email content must be indexed and searchable");

    // OTP code & password-reset token MUST be completely blocked
    let otp_hits = store
        .search_doc_chunks(Some(&["ds-gmail-1".to_string()]), "849201", 5)
        .expect("search otp");
    assert!(otp_hits.is_empty(), "OTP verification code MUST NEVER enter FTS5 index");

    let reset_hits = store
        .search_doc_chunks(Some(&["ds-gmail-1".to_string()]), "supersecret999", 5)
        .expect("search reset token");
    assert!(reset_hits.is_empty(), "password reset token MUST NEVER enter FTS5 index");

    // Verify metadata recorded 2 redacted security emails
    let saved_rec: serde_json::Value = store
        .get_module_record(nola_modules::data_sources::KIND_DATA_SOURCE, "ds-gmail-1")
        .expect("get saved gmail ds")
        .expect("gmail ds exists");
    assert_eq!(
        saved_rec["metadata"]["redacted_security_emails"],
        serde_json::json!(2)
    );

    let _ = server_handle.join();
    std::env::remove_var("NOLA_ALLOW_TEST_IMAP_LOOPBACK");
}

/// Real-scenario E2E verifying Long-Term Memory v3:
/// - Credential / OTP hard filter blocks API keys & OTP verification codes from entering memory.
/// - Hybrid FTS5 + SQLite `memory_embeddings` RRF search retrieves bilingual semantic matches.
/// - Bi-temporal `SUPERSEDE` marks older contradicted memories with `superseded_by` + `valid_until_ms`
///   and preserves the auditable history chain via `get_memory_history_chain`.
/// - L0 `build_core_profile_block` builds a compact `<user_core_profile>` while excluding `Sensitive`
///   memories on cloud routes.
/// - `MemoryWorker::run_sleep_consolidation` merges near-duplicates and promotes high-access preferences.
#[test]
fn real_long_term_memory_v3_hybrid_rrf_supersede_core_profile_and_secret_filter_e2e() {
    use nola_modules::memory::{
        build_core_profile_block, get_memory_history_chain, is_sensitive_credential_memory,
        load_memory_metadata, save_memory_v2, MemoryKind, MemoryMetadata, MemoryOwner,
        MemoryProvenance, MemoryScope, MemorySensitivity, MemoryWorker,
    };
    use nola_types::MemoryItem;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("nola-mem-v3.db");
    let store = nola_store::Store::open(&db_path).expect("open store");

    // 1. Credential & OTP hard filter
    let synthetic_key = ["sk", "proj", "1234567890abcdefghijklmno"].join("-");
    assert!(is_sensitive_credential_memory("API Key", &format!("Use {synthetic_key}")));
    assert!(is_sensitive_credential_memory("Login", "Your verification code is 991204"));
    assert!(!is_sensitive_credential_memory("Dietary preference", "User prefers spicy Sichuan food"));

    // 2. Bi-temporal SUPERSEDE chain + hybrid RRF search
    let m1 = save_memory_v2(
        &store,
        MemoryItem {
            id: "mem-city-1".into(),
            namespace: "default".into(),
            title: "User Residence City".into(),
            content: "User currently lives in Shanghai China".into(),
            tags: vec!["location".into()],
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        },
        MemoryMetadata {
            owner: MemoryOwner::User,
            scope: MemoryScope::Global,
            kind: MemoryKind::Fact,
            confidence: 0.9,
            importance: 0.85,
            ..Default::default()
        },
    )
    .expect("save m1");

    let m2 = save_memory_v2(
        &store,
        MemoryItem {
            id: "mem-city-2".into(),
            namespace: "default".into(),
            title: "User Residence City".into(),
            content: "User relocated to Singapore for engineering leadership".into(),
            tags: vec!["location".into()],
            created_at_ms: 2_000,
            updated_at_ms: 2_000,
        },
        MemoryMetadata {
            owner: MemoryOwner::User,
            scope: MemoryScope::Global,
            kind: MemoryKind::Fact,
            confidence: 0.95,
            importance: 0.9,
            pinned: true,
            provenance: MemoryProvenance {
                source: "user_update".into(),
                supersedes: vec![m1.item.id.clone()],
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("save m2");

    let old_meta = load_memory_metadata(&store, &m1.item.id);
    assert_eq!(old_meta.superseded_by.as_deref(), Some("mem-city-2"));
    assert!(old_meta.valid_until_ms.is_some(), "superseded memory must carry valid_until_ms");

    let chain = get_memory_history_chain(&store, &m2.item.id);
    assert_eq!(chain.len(), 2, "history chain must include both superseded and active versions");
    assert_eq!(chain[0].item.id, "mem-city-1");
    assert_eq!(chain[1].item.id, "mem-city-2");

    // Hybrid RRF search finds m2 by semantic/subword vector + FTS5
    let rrf_hits = store
        .hybrid_search_memories_rrf(Some(&["default"]), "Singapore engineering", None, 5)
        .expect("hybrid rrf search");
    assert!(
        rrf_hits.iter().any(|(it, _)| it.id == "mem-city-2"),
        "hybrid RRF search must surface mem-city-2"
    );

    // 3. L0 Core Profile excludes Sensitive memories on cloud routes
    save_memory_v2(
        &store,
        MemoryItem {
            id: "mem-health-sens".into(),
            namespace: "default".into(),
            title: "Medical Note".into(),
            content: "Private medical record for local model only".into(),
            tags: vec!["health".into()],
            created_at_ms: 3_000,
            updated_at_ms: 3_000,
        },
        MemoryMetadata {
            owner: MemoryOwner::User,
            scope: MemoryScope::Global,
            kind: MemoryKind::Fact,
            confidence: 0.95,
            importance: 0.95,
            sensitivity: MemorySensitivity::Sensitive,
            pinned: true,
            ..Default::default()
        },
    )
    .expect("save sensitive memory");

    let (cloud_profile, _) = build_core_profile_block(&store, None, true, 400)
        .expect("cloud core profile must exist");
    assert!(cloud_profile.contains("Singapore"));
    assert!(
        !cloud_profile.contains("Private medical record"),
        "cloud core profile MUST exclude Sensitive memories"
    );
    let (local_profile, _) = build_core_profile_block(&store, None, false, 400)
        .expect("local core profile must exist");
    assert!(local_profile.contains("Private medical record"));

    // 4. Sleep-time consolidation merges near-duplicates and promotes high-access preferences
    save_memory_v2(
        &store,
        MemoryItem {
            id: "mem-dup-old".into(),
            namespace: "default".into(),
            title: "Rust Coding Style".into(),
            content: "Always use 4 spaces indentation and zero compiler warnings in Rust".into(),
            tags: vec!["coding".into()],
            created_at_ms: 4_000,
            updated_at_ms: 4_000,
        },
        MemoryMetadata {
            kind: MemoryKind::Preference,
            confidence: 0.9,
            importance: 0.85,
            access_count: 5,
            ..Default::default()
        },
    )
    .expect("save dup old");
    save_memory_v2(
        &store,
        MemoryItem {
            id: "mem-dup-new".into(),
            namespace: "default".into(),
            title: "Rust Coding Style".into(),
            content: "Always use 4 spaces indentation and zero compiler warnings in Rust code".into(),
            tags: vec!["coding".into()],
            created_at_ms: 5_000,
            updated_at_ms: 5_000,
        },
        MemoryMetadata {
            kind: MemoryKind::Preference,
            confidence: 0.92,
            importance: 0.88,
            access_count: 4,
            ..Default::default()
        },
    )
    .expect("save dup new");

    let report = MemoryWorker::run_sleep_consolidation(&store).expect("sleep consolidation");
    assert!(report.merged_duplicates >= 1, "expected at least 1 merged duplicate: {report:?}");
    assert!(report.promoted_core_profile >= 1, "expected high-access preference promoted to core_profile: {report:?}");
    let dup_old_meta = load_memory_metadata(&store, "mem-dup-old");
    assert_eq!(dup_old_meta.superseded_by.as_deref(), Some("mem-dup-new"));
}

#[test]
fn real_custom_tools_all_4_drivers_toolsets_vault_and_export_import_e2e() {
    use nola_modules::custom_tools::{
        apply_active_toolsets, execute_custom_tool, export_toolset_bundle, import_toolset_bundle,
        list_custom_tools, list_toolsets, upsert_custom_tool, upsert_toolset, CustomToolDef,
        CustomToolDriver, ToolsetActivationMode, ToolsetDef,
    };
    use nola_tools::{ToolContext, ToolRegistry};
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("nola.db");
    let store = nola_store::Store::open(&db_path).expect("open store");
    let ctx = ToolContext::new(tmp.path());

    // 1. QuickJS driver (real rquickjs sandbox execution)
    let js_tool = upsert_custom_tool(
        &store,
        CustomToolDef {
            id: String::new(),
            name: "calc_discount".into(),
            display_name: "Discount Calculator".into(),
            description: "Compute discounted price".into(),
            parameters_schema: json!({
                "type": "object",
                "properties": {
                    "price": { "type": "number" },
                    "rate": { "type": "number" }
                },
                "required": ["price", "rate"]
            }),
            driver: CustomToolDriver::QuickJs {
                script: "return { final: Math.round(ARGS.price * (1 - ARGS.rate) * 100) / 100 };".into(),
                timeout_secs: 5,
            },
            read_only: true,
            domain: "data".into(),
            enabled: true,
            has_secret: false,
            tags: vec!["finance".into()],
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        None,
    )
    .expect("create js tool");
    let js_res = execute_custom_tool(&store, &js_tool, &ctx, json!({"price": 200, "rate": 0.15}));
    assert!(!js_res.is_error, "QuickJS tool failed: {:?}", js_res.payload);
    assert!(
        js_res.payload.to_model_string().contains("170"),
        "expected 170 in QuickJS output: {}",
        js_res.payload.to_model_string()
    );

    // 2. Shell driver with strict POSIX single-quote injection defense
    let sh_tool = upsert_custom_tool(
        &store,
        CustomToolDef {
            id: String::new(),
            name: "safe_echo_tag".into(),
            display_name: "Safe Echo".into(),
            description: "Echo label safely".into(),
            parameters_schema: json!({
                "type": "object",
                "properties": { "label": { "type": "string" } },
                "required": ["label"]
            }),
            driver: CustomToolDriver::Shell {
                command_template: "printf 'TAG=%s' {{label}}".into(),
                timeout_secs: 10,
                expected_duration_secs: Some(5),
            },
            read_only: true,
            domain: "process".into(),
            enabled: true,
            has_secret: false,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        None,
    )
    .expect("create shell tool");
    let sh_res = execute_custom_tool(
        &store,
        &sh_tool,
        &ctx,
        json!({"label": "hello; echo INJECTED_PWN"}),
    );
    assert!(!sh_res.is_error, "shell tool failed: {:?}", sh_res.payload);
    let sh_val = sh_res.payload.to_model_value();
    let stdout = sh_val["stdout"].as_str().unwrap_or("");
    assert_eq!(stdout, "TAG=hello; echo INJECTED_PWN", "shell arg must be escaped literally");

    // 3. SQLite read-only driver with bound params + write rejection
    let sample_db = tmp.path().join("orders.sqlite");
    {
        let status = std::process::Command::new("sqlite3")
            .arg(&sample_db)
            .arg(
                "CREATE TABLE orders (id INTEGER PRIMARY KEY, region TEXT, amount INTEGER); \
                 INSERT INTO orders VALUES (1, 'apac', 420), (2, 'emea', 180);",
            )
            .status()
            .expect("seed orders sqlite via sqlite3");
        assert!(status.success(), "sqlite3 seeding failed");
    }
    let sql_tool = upsert_custom_tool(
        &store,
        CustomToolDef {
            id: String::new(),
            name: "query_orders_by_region".into(),
            display_name: "Query Orders".into(),
            description: "Read-only query against orders.sqlite".into(),
            parameters_schema: json!({
                "type": "object",
                "properties": { "region": { "type": "string" } },
                "required": ["region"]
            }),
            driver: CustomToolDriver::Sqlite {
                db_path: "orders.sqlite".into(),
                query_template: "SELECT id, region, amount FROM orders WHERE region = ?1".into(),
                param_order: vec!["region".into()],
                max_rows: 50,
            },
            read_only: true,
            domain: "data".into(),
            enabled: true,
            has_secret: false,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        None,
    )
    .expect("create sqlite tool");
    let sql_res = execute_custom_tool(&store, &sql_tool, &ctx, json!({"region": "apac"}));
    assert!(!sql_res.is_error, "sqlite tool failed: {:?}", sql_res.payload);
    let sql_val = sql_res.payload.to_model_value();
    assert_eq!(sql_val["row_count"], 1);
    assert_eq!(sql_val["rows"][0]["amount"], 420);

    // Verify write SQL is rejected
    let bad_sql_def = CustomToolDef {
        driver: CustomToolDriver::Sqlite {
            db_path: "orders.sqlite".into(),
            query_template: "DELETE FROM orders".into(),
            param_order: Vec::new(),
            max_rows: 10,
        },
        ..sql_tool.clone()
    };
    let bad_res = execute_custom_tool(&store, &bad_sql_def, &ctx, json!({}));
    assert!(bad_res.is_error, "write SQL must be rejected");

    // 4. HTTP driver with Vault secret injection + output redaction
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test http");
    let addr = listener.local_addr().expect("local addr");
    let synthetic_secret = ["nola", "vault", "secret", "849201"].join("-");
    let expected_auth = format!("Bearer {synthetic_secret}");
    let expected_auth_srv = expected_auth.clone();
    let echoed_secret_srv = synthetic_secret.clone();
    let srv = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req_text.contains(&expected_auth_srv),
                "expected Authorization header with Vault secret, got: {req_text}"
            );
            let body = format!(r#"{{"ok":true,"echo":"{echoed_secret_srv}"}}"#);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    std::env::set_var("NOLA_ALLOW_TEST_CUSTOM_TOOL_LOOPBACK", "1");
    let http_tool = upsert_custom_tool(
        &store,
        CustomToolDef {
            id: String::new(),
            name: "internal_ping".into(),
            display_name: "Internal Ping".into(),
            description: "Call local API with Vault secret".into(),
            parameters_schema: json!({
                "type": "object",
                "properties": { "q": { "type": "string" } }
            }),
            driver: CustomToolDriver::Http {
                method: "GET".into(),
                url_template: format!("http://{addr}/ping?q={{{{q}}}}"),
                headers: BTreeMap::new(),
                body_template: None,
                auth_header: Some("Authorization".into()),
                auth_prefix: "Bearer ".into(),
                timeout_secs: 5,
            },
            read_only: true,
            domain: "network".into(),
            enabled: true,
            has_secret: false,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        Some(&synthetic_secret),
    )
    .expect("create http tool");
    assert!(http_tool.has_secret, "Vault secret should be recorded");
    let http_res = execute_custom_tool(&store, &http_tool, &ctx, json!({"q": "hello world"}));
    std::env::remove_var("NOLA_ALLOW_TEST_CUSTOM_TOOL_LOOPBACK");
    let _ = srv.join();
    assert!(!http_res.is_error, "HTTP tool failed: {:?}", http_res.payload);
    let http_str = http_res.payload.to_model_string();
    assert!(
        !http_str.contains(&synthetic_secret) && http_str.contains("[REDACTED_SECRET]"),
        "Vault secret must be redacted from tool output: {http_str}"
    );

    // 5. Toolset creation, AlwaysActive promotion, read_only_only tightening, Export (secret-stripped) & Import
    let ts = upsert_toolset(
        &store,
        ToolsetDef {
            id: String::new(),
            name: "Ops Read-Only Pack".into(),
            description: "Read-only ops tools".into(),
            icon: "shield".into(),
            builtin_preset: false,
            builtin_tools: vec!["read_file".into()],
            mcp_servers: Vec::new(),
            custom_tool_ids: vec![js_tool.id.clone(), http_tool.id.clone()],
            excluded_tools: vec!["bash".into()],
            activation_mode: ToolsetActivationMode::AlwaysActive,
            read_only_only: true,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
    )
    .expect("create toolset");

    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        tmp.path().to_path_buf(),
        None,
    ));
    let mut reg = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut reg);
    assert!(reg.get("calc_discount").is_some());
    assert_eq!(
        reg.get("calc_discount").unwrap().spec().tier,
        nola_types::ToolTier::Core,
        "custom tool in AlwaysActive toolset must be promoted to Core tier"
    );
    apply_active_toolsets(&store, &mut reg, &[ts.id.clone()]);
    assert!(reg.get("bash").is_none(), "excluded tool must be unregistered");
    assert!(reg.get("write_file").is_none(), "mutating tool must be removed under read_only_only");
    assert!(reg.get("calc_discount").is_some(), "read-only custom tool must stay active");

    assert!(reg.get("read_file").is_some());
    assert!(reg.get("glob").is_none(), "positive membership must narrow the catalog");
    let mut mixed = nola_tools::ToolRegistry::with_builtin_tools();
    apply_active_toolsets(&store, &mut mixed, &[
        "preset_fullstack_dev".into(), "preset_readonly_code_audit".into(),
    ]);
    assert!(mixed.get("read_file").is_some());
    assert!(mixed.get("write_file").is_none());
    assert!(mixed.all_specs().iter().all(|s| s.read_only || s.schema.name == "tool_search"));
    apply_active_toolsets(&store, &mut mixed, &["deleted-set".into()]);
    assert!(mixed.all_specs().is_empty());

    // Export strips secret presence and flags requires_secrets
    let bundle = export_toolset_bundle(&store, &ts.id).expect("export bundle");
    assert!(bundle.requires_secrets.contains(&"internal_ping".to_string()));
    assert!(bundle.custom_tools.iter().all(|t| !t.has_secret));

    // Import into a fresh store
    let tmp2 = tempfile::tempdir().expect("tempdir2");
    let store2 = nola_store::Store::open(&tmp2.path().join("nola2.db")).expect("open store2");
    let (imported_ts, imported_tools) = import_toolset_bundle(&store2, bundle).expect("import bundle");
    assert_eq!(imported_ts.name, "Ops Read-Only Pack");
    assert_eq!(imported_tools.len(), 2);
    assert_eq!(list_custom_tools(&store2).unwrap().len(), 2);
    assert!(list_toolsets(&store2).unwrap().iter().any(|t| t.id == imported_ts.id));
}

#[test]
fn real_mobile_directory_paging_and_pin_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mobile-directory.db");
    let open = || {
        let store = nola_store::Store::open(&path).unwrap();
        let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_owned(), None);
        (store, suite)
    };
    let (store, suite) = open();
    for index in 0..1025 {
        store.upsert_session(&nola_types::Session {
            id: format!("11111111-2222-3333-4444-{index:012}"),
            title: format!("会话 {index}"),
            workspace_root: tmp.path().to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: index,
            updated_at_ms: index,
        }).unwrap();
    }
    let page = |offset| nola_app::daemon::dispatch_command(&store, &suite, "list_root_conversations",
        &json!({"query":{"directory_only":true,"limit":1024,"offset":offset}})).unwrap();
    assert_eq!(page(0)["conversations"].as_array().unwrap().len(), 1024);
    let last = page(1024);
    assert_eq!(last["conversations"].as_array().unwrap().len(), 1);
    let row = &last["conversations"][0];
    assert_eq!(row["title"], "会话 0");
    let patch = |pin| nola_app::daemon::dispatch_command(&store, &suite, "patch_conversation_configuration",
        &json!({"input":{"conversation_id":row["id"],"expected_revision":row["configurationRevision"],
            "patch_json":json!({"isPinned":pin}).to_string()}})).unwrap();
    assert_eq!(patch(true)["snapshot"]["isPinned"], true);
    assert_eq!(patch(false)["status"], "conflict");
    drop(suite);
    drop(store);
    let (store, suite) = open();
    let result = nola_app::daemon::dispatch_command(&store, &suite, "list_root_conversations",
        &json!({"query":{"directory_only":true,"limit":1,"offset":1024}})).unwrap();
    assert_eq!(store.list_root_directory(1).unwrap()[0].id, row["id"]);
    assert_eq!(result["conversations"][0]["updated_at_ms"], row["updated_at_ms"]);
    assert_eq!(result["conversations"][0]["id"], row["id"]);
    assert_eq!(result["conversations"][0]["isPinned"], true);

    let id = &row["id"];
    let select = |revision, selection| {
        nola_app::daemon::dispatch_command(&store, &suite, "select_conversation_execution",
            &json!({"input":{"conversation_id":id,"expected_revision":revision,"selection":selection}})).unwrap()
    };
    let binding = json!({"baseURL":"http://127.0.0.1:12345"});
    let host = select(2, json!({"kind":"host","binding":binding,"parameters":{},"presentation":{}}));
    assert_eq!(host["snapshot"]["executionHostBinding"], binding);
    let metadata = || nola_app::daemon::dispatch_command(&store, &suite, "load_conversation_metadata",
        &json!({"conversation_id":id})).unwrap();
    let settings = || serde_json::from_str::<serde_json::Value>(metadata()["settings_json"].as_str().unwrap()).unwrap();
    assert_eq!(settings()["executionHostBinding"], binding);
    assert_eq!(settings()["isPinned"], true);
    select(3, json!({"kind":"model","model_id":"configured:test"}));
    assert!(settings().get("executionHostBinding").is_none());
    assert_eq!(settings()["modelSelectionID"], "configured:test");

    // Reopen a document-heavy conversation from the directory. Only the
    // requested rows should cross the native bridge, even on a cold read.
    let document = "附件正文".repeat(700);
    for index in 0..200 {
        store.append_event(id.as_str().unwrap(), "user_message", json!({
            "id": format!("doc-{index}"), "content": document, "display_text": format!("问题 {index}")
        }), 50_000).unwrap();
    }
    let read = |kind, options: serde_json::Value| {
        let mut args = options;
        args["conversation_id"] = id.clone();
        let start = Instant::now();
        let response = nola_app::daemon::dispatch_command(&store, &suite, kind, &args).unwrap();
        let bytes = serde_json::to_vec(&response).unwrap().len();
        eprintln!("{kind} {options_label}: {bytes} bytes in {:?}", start.elapsed(),
            options_label = if args["window_only"] == true || args["header_only"] == true { "compact" } else { "full" });
        response
    };
    let header = read("load_conversation", json!({"header_only":true, "include_source_overrides":true}));
    let full = read("load_conversation", json!({}));
    for field in ["id", "title", "revision", "configuration_revision", "created_at_ms", "updated_at_ms", "settings_json"] {
        assert_eq!(header[field], full[field]);
    }
    assert_eq!(header["isPinned"], true);
    assert!(header["messages"].as_array().unwrap().is_empty());
    assert!(header.get("events").is_none());
    assert_eq!(full["messages"].as_array().unwrap().len(), 200);
    for limit in [2, 80] {
        let kind = "load_conversation_projection_window_v1";
        let window = read(kind, json!({"limit":limit, "window_only":true}));
        let original = read(kind, json!({"limit":limit}));
        assert!(window.get("events").is_none() && window.get("messages").is_none());
        for (key, value) in window.as_object().unwrap() {
            assert_eq!(value, &original[key], "{key}");
        }
        assert_eq!(window["projection"]["messages"].as_array().unwrap().len(), limit);
        assert_eq!(window["before_ordinal"], 200 - limit);
        let page = nola_app::web_api::conversation_message_window(
            &store, id.as_str().unwrap(), None, None, Some(limit as i64),
        );
        assert_eq!(page["beforeOrdinal"], window["before_ordinal"]);
        assert_eq!(page["totalMessageCount"], 200);
        assert!(page.get("events").is_none());
        assert!(!page.to_string().contains("附件正文"));
        assert_eq!(page["messages"][0]["content"], format!("问题 {}", 200 - limit));
        assert_eq!(page["messages"][limit - 1]["content"], "问题 199");
    }
    let mut before = None;
    for (start, end) in [(120, 200), (40, 120), (0, 40)] {
        let page = nola_app::web_api::conversation_message_window(
            &store, id.as_str().unwrap(), before, None, None,
        );
        let rows = page["messages"].as_array().unwrap();
        assert_eq!(rows.len(), end - start);
        for (ordinal, row) in (start..end).zip(rows) {
            assert_eq!(row["content"], format!("问题 {ordinal}"));
        }
        before = page["beforeOrdinal"].as_i64();
        assert_eq!(before, (start > 0).then_some(start as i64));
    }

    // An external writer may replace the same sequence range with a different
    // number of visible rows. A max-sequence-only index would return stale pages.
    let scope = id.as_str().unwrap();
    let writer = nola_store::Store::open(&path).unwrap();
    let window = |before, limit| nola_app::web_api::conversation_message_window(
        &store, scope, before, None, Some(limit),
    );
    let check_index = |count| {
        let stamp = store.transcript_revision().unwrap();
        let index = store.transcript_index(scope, stamp).expect("indexed history");
        assert_eq!(index.message_count, count);
        index
    };
    let started = Instant::now();
    let cold = window(None, 2);
    let cold_time = started.elapsed();
    let index = check_index(200);
    let started = Instant::now();
    let warm = window(None, 2);
    eprintln!("200 documents, last two rows: cold {cold_time:?}, indexed {:?}", started.elapsed());
    assert_eq!(warm, cold);
    assert!(std::sync::Arc::ptr_eq(&index, &check_index(200)));
    let last = writer.latest_event_sequence(scope).unwrap();
    writer.truncate_events_from(scope, last - 4).unwrap();
    for (kind, payload) in [
        ("user_message", json!({"content":"Retry"})),
        ("tool_started", json!({"id":"tool-1","name":"read_file"})),
        ("turn_completed", json!({"final_text":"answer"})),
        ("chat_assistant", json!({"content":"answer","reasoning":"detail"})),
        ("turn_failed", json!({"error":"interrupted"})),
    ] {
        writer.append_event(scope, kind, payload, 50_000).unwrap();
    }
    let expected = nola_app::web_api::reconstruct_v2_messages(&store, scope).0;
    let tail = window(None, 1);
    assert_eq!(tail["totalMessageCount"], 197);
    assert_eq!(tail["messages"][0]["status"], "failed");
    assert!(!std::sync::Arc::ptr_eq(&index, &check_index(197)));
    for end in [197usize, 196, 195, 1, 0] {
        let page = window(Some(end as i64), 1);
        assert_eq!(page["messages"], json!(&expected[end.saturating_sub(1usize)..end]));
        assert_eq!(page["usage"], tail["usage"]);
    }
    store.append_event(scope, "user_message", json!({"content":"Follow up"}), 50_000).unwrap();
    assert_eq!(window(None, 1)["messages"][0]["content"], "Follow up");
    check_index(198);

    let runtime = nola_app::shared_conversation_runtime();
    runtime.begin_turn(scope, "stream-perf".into(), "test".into(), Default::default());
    let delta = nola_engine::AgentEvent::ReasoningDelta { delta: "计划 **分析** ".into() };
    let started = Instant::now();
    for _ in 0..2000 {
        runtime.apply_event(scope, &delta);
    }
    eprintln!("2000 reasoning deltas: {:?}", started.elapsed());
    let snapshot = || nola_app::daemon::dispatch_command(&store, &suite,
        "conversation_runtime_snapshot", &json!({"conversation_id":scope})).unwrap();
    let turn = &snapshot()["live_turn"];
    assert_eq!(turn["reasoning"], "计划 **分析** ".repeat(2000));
    assert_eq!(turn["stage_detail"], format!("{}计划 …", "计划 分析 ".repeat(7)));
    runtime.apply_event(scope, &nola_engine::AgentEvent::StreamReset);
    runtime.apply_event(scope, &nola_engine::AgentEvent::ReasoningDelta {
        delta: "重试中\n# 新的标题".into(),
    });
    assert_eq!(snapshot()["live_turn"]["stage_detail"], "新的标题");
    runtime.finish_turn_ok(scope, "Done", Default::default(), false);

    let session = store.get_session(scope).unwrap().unwrap();
    let summary = || nola_app::web_api::session_to_conversation_json(&store, &session);
    assert_eq!(summary()["message_count"], 198);
    let started = Instant::now();
    for _ in 0..20 {
        assert_eq!(summary()["message_count"], 198);
    }
    eprintln!("20 warm summaries: {:?}", started.elapsed());
    writer.append_event(scope, "chat_user", json!({"content":"External"}), 50_000).unwrap();
    assert_eq!(summary()["message_count"], 199);

    let payload = "payload".repeat(600);
    for i in 0..1000 {
        let task = format!("task-{i}");
        store.put_module_record("durable_task", &task, &json!({
            "task_id": task, "parent_session_id": if i == 0 { scope } else { "other" },
            "status":"completed", "output": payload
        })).unwrap();
    }
    let started = Instant::now();
    for _ in 0..10 {
        let snap = nola_app::daemon::dispatch_command(&store, &suite,
            "conversation_runtime_snapshot", &json!({"conversation_id":scope})).unwrap();
        assert_eq!(snap["background_tasks"].as_array().unwrap().len(), 1);
        assert_eq!(snap["background_tasks"][0]["id"], "task-0");
    }
    eprintln!("10 runtime snapshots: {:?}", started.elapsed());
    let started = Instant::now();
    for _ in 0..5 {
        let result = nola_app::daemon::dispatch_command(&store, &suite, "list_root_conversations",
            &json!({"query":{"directory_only":true,"limit":1024}})).unwrap();
        assert_eq!(result["conversations"].as_array().unwrap().len(), 1024);
    }
    eprintln!("5 directory pages: {:?}", started.elapsed());

    for i in 0..100 {
        let run = format!("run-{i}");
        let item = format!("work-{i}");
        store.put_module_record("orchestration_run", &run, &json!({
            "id":run, "title":run, "conversation_id": if i == 0 { scope } else { "other" },
            "workspace_root":".", "merge_policy":"cautious", "status":"completed",
            "work_item_ids":[item], "created_at_ms":i, "updated_at_ms":i
        })).unwrap();
        store.put_module_record("orchestration_work_item", &item, &json!({
            "id":item, "run_id":run, "title":item, "prompt":payload, "backend":"nola",
            "workspace_mode":"inherit", "status":"completed", "created_at_ms":i, "updated_at_ms":i
        })).unwrap();
    }
    let runs = |args| nola_app::daemon::dispatch_command(&store, &suite, "orchestration_list", &args).unwrap();
    let started = Instant::now();
    let all = runs(json!({}));
    eprintln!("100 orchestration runs: {:?}", started.elapsed());
    assert_eq!(all["runs"].as_array().unwrap().len(), 100);
    assert_eq!(all["runs"][0]["work_items"][0]["id"], "work-99");
    let filtered = runs(json!({"conversation_id":scope}));
    assert_eq!(filtered["runs"], json!([all["runs"][99]]));
    assert_eq!(snapshot()["background_tasks"].as_array().unwrap().len(), 2);

}

#[test]
fn real_embedded_approval_scope_and_cancellation() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let store = nola_store::Store::open(&tmp.path().join("approval.db")).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(), root.clone(), Some(tmp.path().to_path_buf()),
    ));
    let owner = nola_types::new_id();
    let other = nola_types::new_id();
    let caption = "Save the updated document";
    let file = "nola-attachments-v1\nnotes.txt\tTXT\t3\tcontent://docs/notes\ttext/plain\n";
    let launch = |id: &str, profile: &str| {
        CoreAgentTurnPump::start(store.clone(), suite.clone(), root.clone(), &json!({
            "conversation_id": id, "route": {"mode": "local_host", "model": "device"},
            "prompt": format!("{caption}\n\n[User Attachments]\n<attachment name=\"notes.txt\" type=\"TXT\" size=\"3 B\">\nnew\n</attachment>"),
            "user_content_json": json!({"nola.displayMessage": caption, "nola.attachments": file}).to_string(),
            "mobile_safe_builtins": true,
            "permission_profile": profile, "resume": false,
        }))
    };
    assert!(launch(&owner, "invalid").is_err());
    let mut last_request = String::new();
    for (id, path, decision) in [
        (&owner, "a.txt", "allow_once"),
        (&owner, "a.txt", "deny"),
        (&owner, "a.txt", "allow_conversation"),
        (&owner, "a.txt", "reuse"),
        (&owner, "b.txt", "cancel"),
        (&other, "a.txt", "deny"),
        (&owner, ".env", "deny"),
    ] {
        std::fs::write(root.join(path), "old").unwrap();
        let pump = launch(id, "cautious").unwrap();
        let mut sent = false;
        let mut requested = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < deadline, "stalled turn {decision}");
            let event = pump.poll(100);
            let request = &event["request_id"];
            match event["kind"].as_str().unwrap() {
                "local_model_request" => {
                    let response = if sent {
                        json!({"request_id": request, "kind":"completed", "content":"Finished"})
                    } else {
                        sent = true;
                        json!({"request_id": request, "kind":"completed", "tool_calls":[{
                            "id": nola_types::new_id(), "name":"write_file",
                            "arguments":{"path":path, "content":"new","expected_sha256":nola_types::sha256_hex(b"old")}
                        }]})
                    };
                    assert_eq!(pump.respond(&response)["ok"], true);
                }
                "approval_request" => {
                    assert!(!requested && decision != "reuse", "{event}");
                    requested = true;
                    assert_eq!(event["conversation_id"], *id);
                    assert_eq!(event["allow_session_grant"], path != ".env");
                    if path == ".env" {
                        assert_eq!(event["risk_level"], "high");
                        assert_eq!(pump.respond(&json!({"request_id":request, "decision":"allow_conversation"}))["ok"], false);
                    }
                    assert_ne!(request, &last_request);
                    assert_eq!(pump.respond(&json!({"request_id": last_request, "approved":true}))["ok"], false);
                    last_request = request.as_str().unwrap().to_owned();
                    assert_eq!(pump.respond(&json!({"request_id":request, "conversation_id":"wrong", "approved":true}))["ok"], false);
                    assert_eq!(pump.respond(&json!({"request_id":request, "approved":true, "decision":"deny"}))["ok"], false);
                    if decision == "cancel" {
                        pump.cancel();
                    } else {
                        assert_eq!(pump.respond(&json!({"request_id":request, "decision":decision}))["ok"], true);
                    }
                    assert_eq!(pump.respond(&json!({"request_id":request, "approved":true}))["ok"], false);
                }
                "turn_completed" => break,
                "turn_failed" if decision == "cancel" && event["cancelled"] == true => break,
                "turn_failed" | "eof" => panic!("unexpected {event}"),
                _ => {}
            }
        }
        assert_eq!(requested, decision != "reuse", "{decision}");
        let (history, events) = nola_app::web_api::reconstruct_v2_messages(&store, id);
        let user = history.iter().rev().find(|m| m["role"] == "user").unwrap();
        assert_eq!(user["content"], caption);
        assert_eq!(user["attachment_payload"], file);
        assert!(events.iter().any(|e| e["payload"]["content"].as_str()
            .is_some_and(|text| text.ends_with("\nnew\n</attachment>"))));
        let expected = if matches!(decision, "cancel" | "deny") { "old" } else { "new" };
        assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), expected, "{decision}");
        assert!(nola_app::shared_conversation_runtime().interactions().pending_for_conversation(id).is_empty());
    }
    // Stop after the callback actually published both channels. Reopen
    // SQLite and check the same canonical projection used on a cold start.
    let interrupted = nola_types::new_id();
    let pump = launch(&interrupted, "cautious").unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut visible = String::new();
    loop {
        assert!(Instant::now() < deadline, "cancel did not settle");
        let event = pump.poll(100);
        match event["kind"].as_str().unwrap() {
            "local_model_request" => {
                for (kind, delta) in [("reasoning_delta", "已分析"), ("text_delta", "保留这段未完成的回答。")] {
                    assert_eq!(pump.respond(&json!({
                        "request_id": event["request_id"], "kind": kind, "delta": delta,
                    }))["ok"], true);
                }
            }
            "text_delta" => {
                visible.push_str(event["delta"].as_str().unwrap());
                pump.cancel();
            }
            "turn_failed" | "turn_completed" => {
                assert_eq!(event["cancelled"], true);
                break;
            }
            "eof" => panic!("missing cancellation result"),
            _ => {}
        }
    }
    assert!(!visible.is_empty());
    let reopened = nola_store::Store::open(&tmp.path().join("approval.db")).unwrap();
    let (history, _) = nola_app::web_api::reconstruct_v2_messages(&reopened, &interrupted);
    let answer = history.iter().find(|m| m["role"] == "assistant").unwrap();
    assert_eq!(answer["content"], visible);
    assert_eq!(answer["reasoning"], "已分析");
    assert_eq!(answer["status"], "cancelled");
    nola_app::shared_conversation_runtime().interactions().cancel_conversation(&owner, true);
}

#[test]
fn real_control_receipt_recovery_across_restart_e2e() {
    use nola_app::daemon::handle_envelope;

    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let db = nola_store::Store::open(&dir.path().join("control.db")).unwrap();
        let suite = nola_modules::ModulesSuite::new(
            db.clone(),
            dir.path().join("workspace"),
            Some(dir.path().join("home")),
        );
        (db, suite)
    };
    let envelope = |rid: &str, kind: &str, args: Value| {
        json!({
            "protocol_version": 1, "client_id": "ios-application", "request_id": rid,
            "command": {"type": kind, "arguments": args}
        })
    };
    let write = |rid: &str, id: &str, text: &str| {
        envelope(
            rid,
            "conversation_control_patch",
            json!({"conversation_id": id, "patch": {"draft_text": text}}),
        )
    };
    let lookup = |id: &str| envelope("lookup", "command_receipt", json!({"request_id":id}));
    let original = write("save-a", "chat-a", "未发送的草稿");
    let first = {
        let (db, suite) = open();
        let receipt = handle_envelope(&db, &suite, &original);
        assert_eq!(receipt["status"], "committed");
        assert!(receipt["committed_revision"].as_u64().unwrap() > 0);
        let stored = db.get_kv("cmd_receipt:save-a").unwrap().unwrap();
        assert!(!stored.to_string().contains("未发送的草稿"));
        receipt
    };
    let (db, suite) = open();
    let submit = |request: &Value| handle_envelope(&db, &suite, request);
    let recovered = submit(&lookup("save-a"));
    assert_eq!(recovered["result"]["request_id"], "save-a");
    assert_eq!(recovered["result"]["committed_revision"], first["committed_revision"]);
    assert_eq!(recovered["result"]["result"]["control"]["draft_text"], "未发送的草稿");
    assert_eq!(submit(&write("save-b", "chat-b", "另一会话"))["status"], "committed");
    assert_eq!(submit(&write("save-a", "chat-b", "错位"))["status"], "rejected");
    let mut foreign = lookup("save-a");
    foreign["client_id"] = json!("different-client");
    assert_eq!(submit(&foreign)["status"], "rejected");
    let latest = submit(&write("save-new", "chat-a", "后续编辑"));
    let replay = submit(&original);
    assert_eq!(replay["committed_revision"], first["committed_revision"]);
    assert_eq!(replay["result"]["control"], latest["result"]["control"]);
    assert_eq!(submit(&lookup("save-b"))["result"]["result"]["control"]["draft_text"], "另一会话");

    let mut invalid = write("bad", "chat-a", "不可写入");
    invalid["command"]["arguments"]["patch"]["permission_profile"] = json!("invalid");
    let rejected = submit(&invalid);
    assert_eq!(rejected["status"], "rejected");
    assert_eq!(submit(&lookup("bad"))["result"], rejected);
    assert_eq!(submit(&original)["result"]["control"]["draft_text"], "后续编辑");

    // The same command can poll progress or commit a worker observation.
    // Verify the durable effects, not just a classification helper.
    let poll = submit(&envelope("poll", "observe_automation_worker", json!({})));
    assert_eq!(poll["status"], "committed");
    assert!(submit(&lookup("poll"))["result"].is_null());
    let leased = submit(&envelope(
        "leased",
        "observe_automation_worker",
        json!({"input": {"lease": {"occurrence_id":"missing"}, "observation":{"kind":"disconnected"}}}),
    ));
    assert_eq!(leased["result"], false);
    assert_eq!(submit(&lookup("leased"))["result"], leased);
    let capture = submit(&envelope(
        "delegate",
        "capture_mobile_delegation_configuration",
        json!({"config":{"session_id":"chat-a"}, "settings":{"project_root":"device"}}),
    ));
    assert_eq!(capture["status"], "committed");
    assert_eq!(submit(&lookup("delegate"))["result"], capture);
    let plan = submit(&envelope(
        "save-plan",
        "conversation_plan",
        json!({"command":{"type":"get","conversation_id":"chat-a","todos":[]}}),
    ));
    assert_eq!(plan["status"], "committed");
    assert_eq!(submit(&lookup("save-plan"))["result"], plan);
    let query = submit(&envelope(
        "read-plan",
        "conversation_plan",
        json!({"command":{"type":"get","conversation_id":"chat-a"}}),
    ));
    assert_eq!(query["status"], "committed");
    assert!(submit(&lookup("read-plan"))["result"].is_null());

    assert_eq!(query["result"]["revision"], 1);
    let update = |rid: &str, expected: i64, mode: bool| {
        submit(&envelope(
            rid,
            "conversation_plan",
            json!({"command":{"type":"save","conversation_id":"chat-a","todos":["new"],
            "plan_mode":mode,"expected_revision":expected}}),
        ))
    };
    assert_eq!(update("plan-next", 1, true)["result"]["revision"], 2);
    assert_eq!(update("plan-stale", 1, false)["status"], "conflict");
    assert_eq!(submit(&original)["result"]["control"]["plan_mode"], true);
    assert_eq!(
        submit(&lookup("save-b"))["result"]["result"]["control"]["plan_mode"],
        false
    );

    let owner = "config-owner";
    db.upsert_session(&nola_types::Session {
        id: owner.into(),
        title: "保留标题".into(),
        workspace_root: dir.path().display().to_string(),
        model_connection: None,
        model_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    })
    .unwrap();
    db.set_kv(
        "conv_settings:config-owner",
        &json!(r#"{"permissionModeRawValue":"allow_all","custom":42}"#),
    )
    .unwrap();
    db.set_kv("agent_settings", &json!({"permission_profile":"cautious"}))
        .unwrap();
    let state = || nola_app::runtime_state::load_conversation_control_state(&db, owner);
    assert_eq!(state().permission_profile, "allow_all");
    let rename = |rid: &str, expected: u64, source: &str| {
        submit(&envelope(rid, "rename_conversation", json!({"input":{
            "conversation_id":owner, "title":rid, "title_source":source, "expected_revision":expected
        }})))
    };
    let title = rename("手动标题", 1, "manual");
    assert_eq!(title["result"]["revision"], 2, "{title}");
    assert_eq!(rename("旧标题", 1, "manual")["status"], "conflict");
    assert_ne!(rename("自动标题", 2, "first_message")["status"], "committed");
    assert_eq!(db.get_session(owner).unwrap().unwrap().title, "手动标题");
    assert_eq!(state().permission_profile, "allow_all");
    let config = |rid: &str, revision: i64, patch: Value| {
        submit(&envelope(
            rid,
            "patch_conversation_configuration",
            json!({"input":{"conversation_id":owner,"expected_revision":revision,"patch":patch}}),
        ))
    };
    let success = config(
        "inherit",
        1,
        json!({"permissionProfile":null,"selectedModelId":"first","planMode":true}),
    );
    assert_eq!(success["result"]["configuration_revision"], 2, "{success}");
    assert_eq!(state().permission_profile, "cautious");
    assert_eq!(state().model_override.as_deref(), Some("first"));
    let stale = config(
        "old-client",
        1,
        json!({"permissionProfile":"allow_all","selectedModelId":"wrong","planMode":false}),
    );
    assert_eq!(stale["result"]["status"], "conflict", "{stale}");
    assert_eq!(state().permission_profile, "cautious");
    assert!(state().plan_mode);
    assert_eq!(
        db.get_session(owner).unwrap().unwrap().model_id.as_deref(),
        Some("first")
    );
    assert_eq!(
        config(
            "invalid-profile",
            2,
            json!({"permissionModeRawValue":"unknown"})
        )["status"],
        "rejected"
    );
    let stored = db.get_kv("conv_settings:config-owner").unwrap().unwrap();
    let fields: Value = serde_json::from_str(stored.as_str().unwrap()).unwrap();
    assert_eq!(fields["custom"], 42);
    assert!(fields.get("permissionModeRawValue").is_none());
    db.set_kv("conversation_tombstone:config-owner", &json!(true))
        .unwrap();
    assert_eq!(
        config("too-late", 2, json!({"selectedModelId":"wrong"}))["status"],
        "rejected"
    );
    let late = submit(&envelope(
        "late-plan",
        "conversation_plan",
        json!({"command":{"type":"save","conversation_id":owner,"todos":[]}}),
    ));
    assert_eq!(late["status"], "rejected");
    assert!(db.get_kv("plan:config-owner").unwrap().is_none());

    // A failure while recording the receipt must also roll back the draft.
    db.set_kv("app_committed_revision", &json!(u64::MAX)).unwrap();
    assert_eq!(submit(&write("abort", "chat-a", "回滚"))["status"], "rejected");
    assert!(db.get_kv("cmd_receipt:abort").unwrap().is_none());
    assert_eq!(submit(&original)["result"]["control"]["draft_text"], "后续编辑");
}

#[test]
fn real_device_turn_ownership_and_stream_retry_e2e() {
    use nola_app::daemon::dispatch_command;
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str| {
        let db = nola_store::Store::open(&dir.path().join(name)).unwrap();
        let suite = nola_modules::ModulesSuite::new(
            db.clone(),
            dir.path().join("workspace"),
            Some(dir.path().join("home")),
        );
        (db, suite)
    };
    let (db, suite) = open("primary.db");
    let (other, other_suite) = open("separate.db");
    let begin = |owner: &str, run: &str| {
        dispatch_command(
            &db,
            &suite,
            "begin_assistant_turn",
            &json!({
                "conversation_id":owner,"core_config":{},"submission":{"submission_id":run,"type":"user_input"},"user_text":"请继续"
            }),
        )
    };
    let owner = "retry-owner";
    let run_id = "device-retry";
    begin(owner, run_id).unwrap();
    assert_eq!(begin(owner, "busy").unwrap_err().0, "conversation_busy");
    assert_eq!(begin("other", run_id).unwrap_err().0, "conflict");
    assert!(db.get_session("other").unwrap().is_none());
    assert_eq!(
        dispatch_command(&other, &other_suite, "active_run", &json!({})).unwrap()["active"],
        false
    );
    assert_eq!(
        dispatch_command(&db, &suite, "active_run", &json!({})).unwrap()["active"],
        true
    );
    let state = || db.get_kv("committed_run:device-retry").unwrap().unwrap();
    let request = state()["requests"][0].clone();
    let send = |id: &str, attempt: Value, payload: Value| {
        dispatch_command(
            &db,
            &suite,
            "reduce_and_accept_host_response",
            &json!({
                "conversation_id":id,"run_id":run_id,
                "response":{"request_id":request["request_id"],"effect_id":request["effect_id"],"attempt_id":attempt,"payload":payload}
            }),
        )
    };
    let apply = |payload: Value| send(owner, request["attempt_id"].clone(), payload).unwrap();
    apply(json!({"type":"model_attempt_started"}));
    let delta = |channel: &str, text: &str| {
        apply(json!({"type":"model_delta","channel":channel,"delta":text}))
    };
    delta("reasoning", "旧思考");
    delta("text", "旧回答");
    let reset = json!({"type":"model_stream_reset"});
    assert!(send("other", request["attempt_id"].clone(), reset.clone()).is_err());
    assert!(send(owner, json!("stale"), reset.clone()).is_err());
    assert_eq!(state()["assistant_text"], "旧回答");
    let updates = apply(reset);
    assert_eq!(
        updates["assistant_publications"].as_array().unwrap().len(),
        2
    );
    assert_eq!(state()["journal_reasoning_text"], "");
    assert_eq!(state()["assistant_text"], "");
    delta("text", "新回答");
    let part: Value = db
        .get_module_record(
            "assistant_journal_part",
            "retry-owner:device-retry:device-retry:assistant:text",
        )
        .unwrap()
        .unwrap();
    assert_eq!(part["bodies"][0]["content_generation"], "2");
    apply(json!({"type":"cancelled"}));
    assert_eq!(state()["assistant_text"], "新回答");
    assert_eq!(state()["status"], "cancelled");
    assert_eq!(
        dispatch_command(&db, &suite, "active_run", &json!({})).unwrap()["active"],
        false
    );
}
