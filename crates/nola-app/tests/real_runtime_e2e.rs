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
    for expected in ["codex", "claude_code", "antigravity", "opencode", "dsh"] {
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

    // Verify start action produces the real OpenAI OAuth authorize URL (not rejected dynamic_agent_client) and cancel cleans up.
    let started = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "chatgpt_plan_action",
        &json!({ "action": "start" }),
    )
    .expect("dispatch chatgpt_plan_action start");
    assert_eq!(started["state"].as_str(), Some("pending"));
    let auth_url = started["authorizationUrl"]
        .as_str()
        .expect("authorizationUrl must be present");
    assert!(
        auth_url.starts_with("https://auth.openai.com/oauth/authorize?"),
        "must use /oauth/authorize endpoint, got: {auth_url}"
    );
    assert!(
        auth_url.contains("client_id=app_EMoamEEZ73f0CkXaXp7hrann"),
        "must use registered Codex/ChatGPT OAuth client_id, got: {auth_url}"
    );
    assert!(
        auth_url.contains("codex_cli_simplified_flow=true")
            && auth_url.contains("id_token_add_organizations=true")
            && auth_url.contains("originator=codex_cli_rs"),
        "must include required OpenAI OAuth flow parameters, got: {auth_url}"
    );
    assert!(
        !auth_url.contains("dynamic_agent_client") && !auth_url.contains("ext_agent_host_id"),
        "must not emit rejected dynamic_agent_client / ext_agent_host_id parameters: {auth_url}"
    );
    let attempt_id = started["attemptId"].as_str().expect("attemptId");
    let cancelled = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "chatgpt_plan_action",
        &json!({ "action": "cancel", "attemptId": attempt_id }),
    )
    .expect("dispatch chatgpt_plan_action cancel");
    assert_eq!(cancelled["state"].as_str(), Some("signed_out"));
    assert_no_secret_keys_in_json(&cancelled, "daemon chatgpt_plan_action cancel");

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
    let lm_snapshot: Value = client
        .get(format!("{base_url}/api/local-models"))
        .send()
        .expect("GET /api/local-models")
        .error_for_status()
        .expect("GET /api/local-models status")
        .json()
        .expect("parse /api/local-models");
    assert_eq!(
        lm_snapshot["minimumContextWindowTokens"].as_u64(),
        Some(65_536),
        "minimumContextWindowTokens must be 64K (65536): {lm_snapshot}"
    );
    assert_eq!(
        lm_snapshot["defaultContextWindowTokens"].as_u64(),
        Some(262_144),
        "defaultContextWindowTokens must be 256K (262144): {lm_snapshot}"
    );
    assert!(
        lm_snapshot["downloads"].is_array(),
        "/api/local-models must include downloads array: {lm_snapshot}"
    );
    assert!(
        lm_snapshot["engineSetup"].is_object()
            && lm_snapshot["engineSetup"]["status"].is_string()
            && lm_snapshot["engineSetup"]["phase"].is_string(),
        "/api/local-models must include engineSetup state: {lm_snapshot}"
    );

    let lm_rec: Value = client
        .post(format!("{base_url}/api/local-models/recommend"))
        .header("Origin", &base_url)
        .json(&json!({ "engine": "llama.cpp", "source": "huggingface" }))
        .send()
        .expect("POST /api/local-models/recommend")
        .error_for_status()
        .expect("POST recommend status")
        .json()
        .expect("parse recommend");
    if let Some(cands) = lm_rec["candidates"].as_array() {
        for cand in cands {
            let native = cand["nativeContextTokens"].as_u64().unwrap_or(262_144);
            let expected_ctx = 262_144u64.min(native);
            assert_eq!(
                cand["contextTokens"].as_u64(),
                Some(expected_ctx),
                "recommended candidate must use 256K default context (clamped to native): {cand}"
            );
        }
    }

    let lm_setup_status: Value = client
        .get(format!("{base_url}/api/local-models/setup-engine/status"))
        .send()
        .expect("GET /api/local-models/setup-engine/status")
        .error_for_status()
        .expect("GET setup-engine/status")
        .json()
        .expect("parse setup-engine/status");
    assert_eq!(lm_setup_status["ok"].as_bool(), Some(true));
    assert!(
        lm_setup_status["engineSetup"].is_object()
            && lm_setup_status["engineSetup"]["status"].is_string()
            && lm_setup_status["engineSetup"]["phase"].is_string()
            && lm_setup_status["engineSetup"]["downloadedBytes"].is_u64()
            && lm_setup_status["engineSetup"]["percent"].is_f64()
            && lm_setup_status["engineSetup"]["speedBytesPerSec"].is_u64(),
        "setup-engine/status must return structured engineSetup: {lm_setup_status}"
    );

    let lm_setup_cancel: Value = client
        .post(format!("{base_url}/api/local-models/setup-engine/cancel"))
        .header("Origin", &base_url)
        .json(&json!({}))
        .send()
        .expect("POST /api/local-models/setup-engine/cancel")
        .error_for_status()
        .expect("POST setup-engine/cancel")
        .json()
        .expect("parse setup-engine/cancel");
    assert_eq!(lm_setup_cancel["ok"].as_bool(), Some(true));
    assert_eq!(lm_setup_cancel["cancelled"].as_bool(), Some(true));
    assert!(lm_setup_cancel["engineSetup"].is_object());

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

#[test]
fn real_browser_direct_debugging_autostart_and_background_click_e2e() {
    use nola_tools::browser::BrowserTool;
    use nola_tools::{ToolContext, ToolHandler};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    // 1. Start a real local HTTP server serving an interactive page.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop_server = Arc::new(AtomicBool::new(false));
    let stop_flag = stop_server.clone();
    let server_handle = std::thread::spawn(move || {
        let html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Nola Direct Debug E2E</title></head>
<body>
  <button id="inc" onclick="const el=document.getElementById('count'); el.textContent=String(Number(el.textContent)+1);">Increment</button>
  <span id="count">0</span>
</body>
</html>"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut ctx = ToolContext::new(tmp.path());
    ctx.session_id = "browser-e2e".into();
    ctx.network_allowed = true;

    let tool = BrowserTool;
    let url = format!("http://127.0.0.1:{port}/");

    // 2. Call navigate directly WITHOUT calling action="start" first.
    let nav = tool.execute(
        &ctx,
        json!({
            "action": "navigate",
            "url": url,
            "headless": true
        }),
    );
    assert!(
        !nav.is_error,
        "direct browser navigate must auto-start managed Chromium CDP without requiring start first: {:?}",
        nav
    );
    assert!(ctx.browser.is_running(), "managed browser must be running after auto-start");

    // 3. Snapshot and verify stable ref assignment.
    let snap = tool.execute(&ctx, json!({ "action": "snapshot" }));
    assert!(!snap.is_error, "snapshot failed: {:?}", snap);
    let snap_val = match &snap.payload {
        nola_types::ToolModelPayload::Structured { model_data, .. } => model_data.clone(),
        _ => Value::Null,
    };
    let elements = snap_val
        .get("elements")
        .or_else(|| snap_val.get("interactive"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let button_ref = elements
        .iter()
        .find(|el| {
            el.get("text")
                .and_then(Value::as_str)
                .map(|t| t.contains("Increment"))
                .unwrap_or(false)
        })
        .and_then(|el| el.get("ref").and_then(Value::as_str))
        .map(ToString::to_string)
        .unwrap_or_else(|| "e1".to_string());

    // 4. Click button via all 3 mechanisms: ref, CSS selector, and raw (x, y) coordinates.
    let click_ref = tool.execute(&ctx, json!({ "action": "click", "ref": button_ref }));
    assert!(!click_ref.is_error, "background CDP ref click failed: {:?}", click_ref);

    let click_sel = tool.execute(&ctx, json!({ "action": "click", "selector": "#inc" }));
    assert!(!click_sel.is_error, "background CDP selector click failed: {:?}", click_sel);

    let rect_eval = tool.execute(
        &ctx,
        json!({
            "action": "eval",
            "expression": "(() => { const r = document.getElementById('inc').getBoundingClientRect(); return JSON.stringify({ x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }); })()"
        }),
    );
    assert!(!rect_eval.is_error, "rect eval failed: {:?}", rect_eval);
    let rect_str = match &rect_eval.payload {
        nola_types::ToolModelPayload::Structured { model_data, .. } => model_data
            .get("value")
            .or_else(|| model_data.get("result"))
            .and_then(Value::as_str)
            .unwrap_or("{}"),
        _ => "{}",
    };
    let rect_json: Value = serde_json::from_str(rect_str).expect("parse button rect JSON");
    let bx = rect_json["x"].as_f64().expect("button center x");
    let by = rect_json["y"].as_f64().expect("button center y");
    let click_xy = tool.execute(&ctx, json!({ "action": "click", "x": bx, "y": by }));
    assert!(!click_xy.is_error, "background CDP (x,y) click failed: {:?}", click_xy);

    // 5. Verify DOM state updated by all 3 real clicks (0 -> 3).
    let eval = tool.execute(
        &ctx,
        json!({ "action": "eval", "expression": "document.getElementById('count').textContent" }),
    );
    assert!(!eval.is_error, "eval failed: {:?}", eval);
    let eval_data = match &eval.payload {
        nola_types::ToolModelPayload::Structured { model_data, .. } => model_data,
        _ => &Value::Null,
    };
    let count_text = eval_data
        .get("value")
        .or_else(|| eval_data.get("result"))
        .and_then(Value::as_str)
        .unwrap_or("");
    assert_eq!(
        count_text, "3",
        "real CDP ref + selector + (x,y) clicks must increment #count from 0 to 3; eval={:?}",
        eval.payload
    );

    // 6. Disconnected target="attached" must fail fast with clear extension/managed guidance and never suggest computer fallback.
    let attached_err = tool.execute(&ctx, json!({ "target": "attached", "action": "tabs" }));
    assert!(attached_err.is_error, "disconnected attached target must return error");
    let attached_msg = serde_json::to_string(&attached_err.payload).unwrap_or_default();
    assert!(
        attached_msg.contains("Nola Native Browser Bridge")
            && attached_msg.contains("managed")
            && attached_msg.contains("computer"),
        "disconnected attached error must guide extension/managed and forbid computer fallback: {attached_msg}"
    );

    // 7. Cleanly stop managed browser and HTTP server.
    let stopped = tool.execute(&ctx, json!({ "action": "stop" }));
    assert!(!stopped.is_error, "stop failed: {:?}", stopped);
    assert!(!ctx.browser.is_running(), "managed browser must stop cleanly");

    stop_server.store(true, Ordering::Relaxed);
    let _ = server_handle.join();
}

#[test]
fn real_scheduled_automation_creation_time_authorization_and_grant_revocation_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("auto-auth-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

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

    let _child = ChildGuard(cmd.spawn().expect("spawn live nola web"));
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

    // 1. POST /api/scheduled-actions with `authorizationApproved: false` -> no grants persisted yet.
    let created: Value = client
        .post(format!("{base_url}/api/scheduled-actions"))
        .header("Origin", &base_url)
        .json(&json!({
            "name": "Fingerprint-Bound Post-Create Automation",
            "format": "agent",
            "prompt": "Summarize daily workspace changes",
            "frequency": "daily",
            "time": "09:00",
            "enabled": false,
            "approvedCapabilities": ["files", "shell", "network"],
            "authorizationApproved": false
        }))
        .send()
        .expect("POST /api/scheduled-actions")
        .error_for_status()
        .expect("POST /api/scheduled-actions status")
        .json()
        .expect("parse automation create");
    let created_action = &created["action"];
    let action_id = created_action["id"]
        .as_str()
        .unwrap_or_else(|| panic!("missing action id: {created}"))
        .to_string();
    let prefix = format!("automation_grant:{action_id}:");
    assert_eq!(created_action["authorizationApproved"], json!(false));
    assert!(
        created_action["authorizationFingerprint"].is_null(),
        "unauthorized automation must not have authorizationFingerprint yet: {created_action}"
    );
    assert!(
        created_action["authorizedAtMs"].is_null(),
        "unauthorized automation must not have authorizedAtMs yet: {created_action}"
    );

    let store = nola_store::Store::open(&db_path).expect("open real SQLite store");
    let initial_grants = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant before authorize");
    assert!(
        !initial_grants.iter().any(|r| {
            r.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with(&prefix))
        }),
        "no automation_grant:* records should be persisted before /authorize: {initial_grants:?}"
    );
    let policy_initial: Value = client
        .get(format!("{base_url}/api/security/policy"))
        .send()
        .expect("GET /api/security/policy before authorize")
        .error_for_status()
        .expect("GET /api/security/policy before authorize status")
        .json()
        .expect("parse initial policy");
    let rules_initial = policy_initial["saved_rules"]["permission_rules"]
        .as_array()
        .expect("initial permission_rules array");
    assert!(
        !rules_initial
            .iter()
            .any(|r| r["id"].as_str().is_some_and(|id| id.starts_with(&prefix))),
        "no automation grants should appear in policy before /authorize: {rules_initial:?}"
    );

    // 2. POST /api/scheduled-actions/{id}/authorize -> authorizationApproved: true,
    //    authorizationFingerprint set, automation_grant:{id}:* persisted and visible in policy.
    let authorized: Value = client
        .post(format!("{base_url}/api/scheduled-actions/{action_id}/authorize"))
        .header("Origin", &base_url)
        .json(&json!({
            "approvedCapabilities": ["files", "shell", "network"]
        }))
        .send()
        .expect("POST /api/scheduled-actions/{id}/authorize")
        .error_for_status()
        .expect("POST /api/scheduled-actions/{id}/authorize status")
        .json()
        .expect("parse automation authorize");
    let auth_action = &authorized["action"];
    assert_eq!(auth_action["authorizationApproved"], json!(true));
    assert!(
        auth_action["authorizedAtMs"].as_i64().is_some_and(|ts| ts > 0),
        "authorizedAtMs must be populated on /authorize: {auth_action}"
    );
    let fp1 = auth_action["authorizationFingerprint"]
        .as_str()
        .filter(|s| s.len() == 64)
        .unwrap_or_else(|| panic!("missing 64-char authorizationFingerprint: {auth_action}"))
        .to_string();
    let created_caps: Vec<&str> = auth_action["approvedCapabilities"]
        .as_array()
        .expect("approvedCapabilities array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        created_caps.contains(&"files")
            && created_caps.contains(&"shell")
            && created_caps.contains(&"network"),
        "expected files/shell/network in approvedCapabilities: {created_caps:?}"
    );

    let grant_records = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant records after authorize");
    for (domain, expected_pattern) in [
        ("files", "write_file"),
        ("shell", "bash"),
        ("network", "web_fetch"),
    ] {
        let expected_id = format!("automation_grant:{action_id}:{domain}");
        let rec = grant_records
            .iter()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(expected_id.as_str()))
            .unwrap_or_else(|| {
                panic!("missing durable grant {expected_id} in SQLite: {grant_records:?}")
            });
        assert_eq!(rec["source"], json!("automation_creation"));
        assert_eq!(rec["capability_pattern"], json!(expected_pattern));
        assert_eq!(rec["decision"], json!("allow"));
        assert_eq!(rec["session_id"], json!(format!("automation:{action_id}")));
    }

    let policy_after_auth: Value = client
        .get(format!("{base_url}/api/security/policy"))
        .send()
        .expect("GET /api/security/policy after authorize")
        .error_for_status()
        .expect("GET /api/security/policy after authorize status")
        .json()
        .expect("parse security policy");
    let rules_after_auth = policy_after_auth["saved_rules"]["permission_rules"]
        .as_array()
        .expect("saved_rules.permission_rules array");
    for domain in ["files", "shell", "network"] {
        let expected_id = format!("automation_grant:{action_id}:{domain}");
        assert!(
            rules_after_auth
                .iter()
                .any(|r| r["id"].as_str() == Some(expected_id.as_str())
                    && r["source"].as_str() == Some("automation_creation")),
            "grant {expected_id} missing from GET /api/security/policy: {rules_after_auth:?}"
        );
    }

    // 3. PATCH changing ONLY harmless fields (name, time, enabled) -> authorizationApproved stays
    //    true, authorizationFingerprint unchanged, grants intact (NO re-approval!).
    let patched_harmless: Value = client
        .patch(format!("{base_url}/api/scheduled-actions/{action_id}"))
        .header("Origin", &base_url)
        .json(&json!({
            "name": "Renamed Harmless Automation",
            "time": "10:30",
            "enabled": true
        }))
        .send()
        .expect("PATCH harmless fields")
        .error_for_status()
        .expect("PATCH harmless fields status")
        .json()
        .expect("parse harmless PATCH");
    let harmless_action = &patched_harmless["action"];
    assert_eq!(harmless_action["name"], json!("Renamed Harmless Automation"));
    assert_eq!(harmless_action["time"], json!("10:30"));
    assert_eq!(harmless_action["enabled"], json!(true));
    assert_eq!(harmless_action["authorizationApproved"], json!(true));
    assert_eq!(
        harmless_action["authorizationFingerprint"],
        json!(fp1),
        "harmless edit must not change authorizationFingerprint: {harmless_action}"
    );
    let grants_after_harmless = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant after harmless PATCH");
    for domain in ["files", "shell", "network"] {
        let expected_id = format!("automation_grant:{action_id}:{domain}");
        assert!(
            grants_after_harmless
                .iter()
                .any(|r| r.get("id").and_then(Value::as_str) == Some(expected_id.as_str())),
            "harmless PATCH must keep grant {expected_id} intact: {grants_after_harmless:?}"
        );
    }

    // 4. PATCH changing execution-sensitive `prompt` -> authorizationApproved flips to false,
    //    authorizationFingerprint cleared, old grants revoked!
    let patched_sensitive: Value = client
        .patch(format!("{base_url}/api/scheduled-actions/{action_id}"))
        .header("Origin", &base_url)
        .json(&json!({
            "prompt": "Summarize daily workspace changes and inspect git status"
        }))
        .send()
        .expect("PATCH sensitive prompt")
        .error_for_status()
        .expect("PATCH sensitive prompt status")
        .json()
        .expect("parse sensitive PATCH");
    let sensitive_action = &patched_sensitive["action"];
    assert_eq!(
        sensitive_action["authorizationApproved"],
        json!(false),
        "changing prompt must invalidate authorizationApproved: {sensitive_action}"
    );
    assert!(
        sensitive_action["authorizationFingerprint"].is_null(),
        "changing prompt must clear authorizationFingerprint: {sensitive_action}"
    );
    let grants_after_sensitive = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant after sensitive PATCH");
    assert!(
        !grants_after_sensitive.iter().any(|r| {
            r.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with(&prefix))
        }),
        "changing prompt must revoke old automation grants: {grants_after_sensitive:?}"
    );

    // 5. Re-authorize via POST /api/scheduled-actions/{id}/authorize -> authorizationApproved
    //    returns to true with new fingerprint and fresh grants!
    let reauthorized: Value = client
        .post(format!("{base_url}/api/scheduled-actions/{action_id}/authorize"))
        .header("Origin", &base_url)
        .json(&json!({
            "approvedCapabilities": ["files", "shell", "network"]
        }))
        .send()
        .expect("re-authorize automation")
        .error_for_status()
        .expect("re-authorize automation status")
        .json()
        .expect("parse re-authorize response");
    let reauth_action = &reauthorized["action"];
    assert_eq!(reauth_action["authorizationApproved"], json!(true));
    let fp2 = reauth_action["authorizationFingerprint"]
        .as_str()
        .filter(|s| s.len() == 64)
        .unwrap_or_else(|| panic!("missing new authorizationFingerprint: {reauth_action}"))
        .to_string();
    assert_ne!(
        fp2, fp1,
        "re-authorized fingerprint after prompt change must differ from original fingerprint"
    );
    let grants_after_reauth = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant after re-authorize");
    for domain in ["files", "shell", "network"] {
        let expected_id = format!("automation_grant:{action_id}:{domain}");
        assert!(
            grants_after_reauth
                .iter()
                .any(|r| r.get("id").and_then(Value::as_str) == Some(expected_id.as_str())),
            "re-authorize must restore grant {expected_id}: {grants_after_reauth:?}"
        );
    }

    // 6. Revoke `shell` via DELETE /api/security/policy/rules/{grant_id} -> removed from active
    //    capabilities; DELETE /api/scheduled-actions/{id} -> cleans up all remaining grants.
    let shell_grant_id = format!("automation_grant:{action_id}:shell");
    let policy_after_revoke: Value = client
        .delete(format!(
            "{base_url}/api/security/policy/rules/{shell_grant_id}"
        ))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/security/policy/rules/{grant_id}")
        .error_for_status()
        .expect("DELETE rule status")
        .json()
        .expect("parse policy after revoke");
    let rules_after_revoke = policy_after_revoke["saved_rules"]["permission_rules"]
        .as_array()
        .expect("saved_rules.permission_rules after revoke");
    assert!(
        !rules_after_revoke
            .iter()
            .any(|r| r["id"].as_str() == Some(shell_grant_id.as_str())),
        "revoked shell grant {shell_grant_id} must be gone from policy: {rules_after_revoke:?}"
    );
    assert!(
        rules_after_revoke.iter().any(|r| {
            r["id"].as_str() == Some(format!("automation_grant:{action_id}:files").as_str())
        }) && rules_after_revoke.iter().any(|r| {
            r["id"].as_str() == Some(format!("automation_grant:{action_id}:network").as_str())
        }),
        "files and network grants must remain after revoking shell: {rules_after_revoke:?}"
    );

    // Active automation capabilities in Rust & GET /api/scheduled-actions must no longer include `shell`.
    let active_caps = nola_modules::automations_messaging::active_automation_approved_capabilities(
        &store,
        &action_id,
        reauth_action,
    );
    assert_eq!(
        active_caps,
        vec!["files".to_string(), "network".to_string()],
        "revoking shell grant must remove it from active_automation_approved_capabilities"
    );

    let listed: Value = client
        .get(format!("{base_url}/api/scheduled-actions"))
        .send()
        .expect("GET /api/scheduled-actions")
        .error_for_status()
        .expect("GET /api/scheduled-actions status")
        .json()
        .expect("parse scheduled-actions list");
    let listed_item = listed["actions"]
        .as_array()
        .expect("actions array")
        .iter()
        .find(|a| a["id"].as_str() == Some(action_id.as_str()))
        .expect("created automation in list");
    let listed_caps: Vec<&str> = listed_item["approvedCapabilities"]
        .as_array()
        .expect("listed approvedCapabilities")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        listed_caps.contains(&"files")
            && listed_caps.contains(&"network")
            && !listed_caps.contains(&"shell"),
        "GET /api/scheduled-actions must omit revoked shell capability: {listed_caps:?}"
    );

    // Delete the automation and verify all remaining grants are cleaned up.
    let del_resp = client
        .delete(format!("{base_url}/api/scheduled-actions/{action_id}"))
        .header("Origin", &base_url)
        .send()
        .expect("DELETE /api/scheduled-actions/{id}");
    assert!(
        del_resp.status().is_success(),
        "DELETE /api/scheduled-actions/{action_id} failed: {}",
        del_resp.status()
    );

    let policy_after_delete: Value = client
        .get(format!("{base_url}/api/security/policy"))
        .send()
        .expect("GET /api/security/policy after delete")
        .error_for_status()
        .expect("GET /api/security/policy after delete status")
        .json()
        .expect("parse policy after delete");
    let rules_after_delete = policy_after_delete["saved_rules"]["permission_rules"]
        .as_array()
        .expect("saved_rules.permission_rules after delete");
    assert!(
        !rules_after_delete
            .iter()
            .any(|r| r["id"].as_str().is_some_and(|id| id.starts_with(&prefix))),
        "deleting automation must clean up all automation grants from security policy: {rules_after_delete:?}"
    );
    let remaining_records = store
        .list_module_records::<Value>("permission_grant")
        .expect("list permission_grant after delete");
    assert!(
        !remaining_records.iter().any(|r| {
            r.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with(&prefix))
        }),
        "deleting automation must clean up all automation_grant:* records from SQLite: {remaining_records:?}"
    );
}

#[test]
fn real_embedded_plan_mode_attachments_and_edited_resend() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let target_file = root.join("plan_guard.txt");
    std::fs::write(&target_file, "old").unwrap();

    let store = nola_store::Store::open(&tmp.path().join("embedded_plan.db")).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        root.clone(),
        Some(tmp.path().to_path_buf()),
    ));

    // 1. Explicit `plan_mode: true` blocks `write_file` even under `allow_all`.
    let conv_explicit = nola_types::new_id();
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_explicit,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "Try writing a file while in explicit plan mode",
            "mobile_safe_builtins": true,
            "permission_profile": "allow_all",
            "plan_mode": true,
            "resume": false,
        }),
    )
    .expect("start explicit plan_mode turn");

    let mut sent_tool_call = false;
    let mut blocked_in_plan_mode = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "explicit plan_mode turn stalled");
        let ev = pump.poll(100);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                let req_id = ev["request_id"].as_str().unwrap();
                let reply = if !sent_tool_call {
                    sent_tool_call = true;
                    json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "tool_calls": [{
                            "id": nola_types::new_id(),
                            "name": "write_file",
                            "arguments": {
                                "path": "plan_guard.txt",
                                "content": "mutated",
                                "expected_sha256": nola_types::sha256_hex(b"old")
                            }
                        }]
                    })
                } else {
                    json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "content": "Plan proposed without mutating files."
                    })
                };
                assert_eq!(pump.respond(&reply)["ok"], true);
            }
            "tool_finished" => {
                if ev["name"] == "write_file" {
                    assert_eq!(ev["is_error"], true, "write_file must be blocked in plan mode: {ev}");
                    let summary = ev["summary"].as_str().unwrap_or("");
                    assert!(
                        summary.contains("Plan Mode") || summary.contains("plan_mode_blocked"),
                        "expected Plan Mode block message, got: {summary}"
                    );
                    blocked_in_plan_mode = true;
                }
            }
            "approval_request" => panic!("plan_mode must block without prompting for approval: {ev}"),
            "turn_completed" => break,
            "turn_failed" | "eof" => panic!("unexpected terminal event: {ev}"),
            _ => {}
        }
    }
    assert!(blocked_in_plan_mode, "expected write_file to be blocked by Plan Mode");
    assert_eq!(std::fs::read_to_string(&target_file).unwrap(), "old");

    // 2. Persisted `nola_engine::set_plan_mode` is enforced when `plan_mode` is omitted from request.
    let conv_persisted = nola_types::new_id();
    nola_engine::set_plan_mode(&store, &conv_persisted, true).expect("persist plan_mode");
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_persisted,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "Try writing a file with persisted plan mode",
            "mobile_safe_builtins": true,
            "permission_profile": "allow_all",
            "resume": false,
        }),
    )
    .expect("start persisted plan_mode turn");

    let mut sent_tool_call = false;
    let mut blocked_persisted = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "persisted plan_mode turn stalled");
        let ev = pump.poll(100);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                let req_id = ev["request_id"].as_str().unwrap();
                let reply = if !sent_tool_call {
                    sent_tool_call = true;
                    json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "tool_calls": [{
                            "id": nola_types::new_id(),
                            "name": "write_file",
                            "arguments": {
                                "path": "plan_guard.txt",
                                "content": "mutated",
                                "expected_sha256": nola_types::sha256_hex(b"old")
                            }
                        }]
                    })
                } else {
                    json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "content": "Blocked by persisted Plan Mode."
                    })
                };
                assert_eq!(pump.respond(&reply)["ok"], true);
            }
            "tool_finished" => {
                if ev["name"] == "write_file" {
                    assert_eq!(ev["is_error"], true);
                    blocked_persisted = true;
                }
            }
            "turn_completed" => break,
            "turn_failed" | "eof" => panic!("unexpected terminal event: {ev}"),
            _ => {}
        }
    }
    assert!(blocked_persisted, "expected persisted Plan Mode to block write_file");
    assert_eq!(std::fs::read_to_string(&target_file).unwrap(), "old");

    // 3. `attachments` (text + image data_url) and `is_edited_resend: true` (fresh history).
    let conv_att = nola_types::new_id();
    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_att,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "Summarize these attachments",
            "attachments": [
                {
                    "name": "spec.txt",
                    "mime_type": "text/plain",
                    "extracted_text": "SPEC_TOKEN_42"
                },
                {
                    "name": "pixel.png",
                    "data_url": format!("data:image/png;base64,{tiny_png_b64}")
                }
            ],
            "mobile_safe_builtins": true,
            "permission_profile": "cautious",
        }),
    )
    .expect("start attachment turn");

    let mut saw_text_attachment = false;
    let mut saw_image_attachment = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "attachment turn stalled");
        let ev = pump.poll(100);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                let messages = ev["messages"].as_array().unwrap();
                for msg in messages.iter().filter(|m| m["role"] == "user") {
                    if let Some(parts) = msg["content"].as_array() {
                        for part in parts {
                            if part["type"] == "text"
                                && part["text"].as_str().unwrap_or("").contains("SPEC_TOKEN_42")
                            {
                                saw_text_attachment = true;
                            }
                            if part["type"] == "image_url"
                                && part["image_url"]["url"]
                                    .as_str()
                                    .unwrap_or("")
                                    .starts_with("data:image/png;base64,")
                            {
                                saw_image_attachment = true;
                            }
                        }
                    }
                }
                let req_id = ev["request_id"].as_str().unwrap();
                assert_eq!(
                    pump.respond(&json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "content": "Saw SPEC_TOKEN_42 and image."
                    }))["ok"],
                    true
                );
            }
            "turn_completed" => break,
            "turn_failed" | "eof" => panic!("unexpected terminal event: {ev}"),
            _ => {}
        }
    }
    assert!(saw_text_attachment, "expected extracted_text attachment in user prompt");
    assert!(saw_image_attachment, "expected image_url attachment in user message");

    // Now run an edited resend on the same conversation and verify fresh history (no prior SPEC_TOKEN_42).
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_att,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "Edited fresh prompt",
            "is_edited_resend": true,
            "mobile_safe_builtins": true,
            "permission_profile": "cautious",
        }),
    )
    .expect("start edited resend turn");

    let mut verified_fresh_history = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "edited resend turn stalled");
        let ev = pump.poll(100);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                let messages = ev["messages"].as_array().unwrap();
                let serialized = serde_json::to_string(messages).unwrap();
                assert!(
                    !serialized.contains("SPEC_TOKEN_42"),
                    "is_edited_resend must not resume prior history: {serialized}"
                );
                assert!(
                    serialized.contains("Edited fresh prompt"),
                    "edited resend must send the new prompt: {serialized}"
                );
                verified_fresh_history = true;
                let req_id = ev["request_id"].as_str().unwrap();
                assert_eq!(
                    pump.respond(&json!({
                        "request_id": req_id,
                        "kind": "completed",
                        "content": "Fresh edited reply."
                    }))["ok"],
                    true
                );
            }
            "turn_completed" => break,
            "turn_failed" | "eof" => panic!("unexpected terminal event: {ev}"),
            _ => {}
        }
    }
    assert!(verified_fresh_history, "expected edited resend to run with fresh history");
}

#[test]
fn real_plugin_workspace_html_and_dsh_cordis_e2e() {
    use nola_app::daemon::dispatch_command;
    use nola_tools::{ToolContext, ToolRegistry};

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("plugin-workspace-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    let src_root = tmp.path().join("plugin-sources");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::create_dir_all(&src_root).unwrap();

    // 1. Create a real HTML plugin (`nola-plugin.json` + `ui/index.html`) on disk.
    let html_src = src_root.join("research-board-src");
    std::fs::create_dir_all(html_src.join("ui")).unwrap();
    std::fs::write(
        html_src.join("ui/index.html"),
        "<!doctype html><html><body><h1>Research Board</h1></body></html>",
    )
    .unwrap();
    std::fs::write(
        html_src.join("nola-plugin.json"),
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "id": "research-board",
            "name": "Research Board",
            "version": "1.2.0",
            "pages": [{
                "id": "board",
                "title": "Research Board",
                "title_i18n": { "zh-Hans": "研究看板" },
                "icon": "square.grid.2x2",
                "render_mode": "html",
                "entry": "ui/index.html",
                "sidebar": { "default_pinned": true, "order": 20 },
                "keep_alive": true,
                "permissions": ["storage.plugin", "chat.send"]
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    // 2. Create a real unmodified DeepSeek Harness (`dsh_cordis`) plugin on disk
    // (`package.json` with `exports["./client"]` + `dsh.client`, NO `nola-plugin.json`).
    let dsh_src = src_root.join("dsh-panel-src");
    std::fs::create_dir_all(dsh_src.join("dist")).unwrap();
    std::fs::write(dsh_src.join("dist/client.js"), "export default function Panel() {}").unwrap();
    std::fs::write(
        dsh_src.join("package.json"),
        serde_json::to_string_pretty(&json!({
            "name": "@deepseek-ai/demo-harness-panel",
            "version": "0.4.0",
            "exports": {
                "./client": "./dist/client.js"
            },
            "dsh": {
                "displayName": "Demo Harness Panel",
                "title_i18n": { "zh-Hans": "演示面板" },
                "client": "./dist/client.js"
            }
        }))
        .unwrap(),
    )
    .unwrap();

    // 3. Start real `nola web` server on an ephemeral port.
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
    let _child = ChildGuard(cmd.spawn().expect("spawn real nola web binary"));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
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
    assert!(healthy, "real nola web server failed to become healthy");

    // 4. Install HTML plugin via HTTP `/api/harness-plugins`.
    let install_html_resp: Value = client
        .post(format!("{base_url}/api/harness-plugins"))
        .header("Origin", &base_url)
        .json(&json!({
            "action": "install",
            "runtime": "dsh",
            "profile": "web",
            "source": html_src.to_str().unwrap()
        }))
        .send()
        .expect("POST /api/harness-plugins install html")
        .json()
        .expect("parse install html json");
    assert_eq!(install_html_resp["ok"], true, "HTML plugin install failed: {install_html_resp}");
    assert_eq!(install_html_resp["installed"]["id"], "research-board");

    // 5. Install DSH plugin via real `plugin_manage` tool (also verify SSRF/scheme guard).
    let store = nola_store::Store::open(&db_path).expect("open shared e2e store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        ws_dir.clone(),
        Some(tmp.path().to_path_buf()),
    ));
    let mut registry = ToolRegistry::with_builtin_tools();
    nola_modules::local_models_plugins::register_tools(&suite, &mut registry);
    let tool = registry.get("plugin_manage").expect("plugin_manage tool registered");
    let ctx = ToolContext::new(&ws_dir);

    let ssrf_res = tool.execute(
        &ctx,
        json!({ "action": "install", "source": "http://127.0.0.1:9/evil.git" }),
    );
    assert!(ssrf_res.is_error, "loopback git URL must be rejected by SSRF guard");

    let bad_scheme_res = tool.execute(
        &ctx,
        json!({ "action": "install", "source": "file:///etc/passwd" }),
    );
    assert!(bad_scheme_res.is_error, "non-http(s) URL scheme must be rejected");

    let dsh_install = tool.execute(
        &ctx,
        json!({ "action": "install", "source": dsh_src.to_str().unwrap() }),
    );
    assert!(
        !dsh_install.is_error,
        "DSH cordis plugin install must succeed cleanly even without dsh CLI: {:?}",
        dsh_install.payload
    );
    let dsh_plugin_id = "deepseek-ai-demo-harness-panel";

    // 6. Smoke-test BOTH plugins via `plugin_manage(action="test")`, HTTP `/api/plugins/{id}/test`, and Daemon `plugin_test`.
    let tool_test_html = tool.execute(&ctx, json!({ "action": "test", "id": "research-board" }));
    assert!(!tool_test_html.is_error, "plugin_manage test html failed: {:?}", tool_test_html.payload);
    let tool_test_dsh = tool.execute(&ctx, json!({ "action": "test", "id": dsh_plugin_id }));
    assert!(!tool_test_dsh.is_error, "plugin_manage test dsh failed: {:?}", tool_test_dsh.payload);

    let http_test_dsh: Value = client
        .post(format!("{base_url}/api/plugins/{dsh_plugin_id}/test"))
        .header("Origin", &base_url)
        .json(&json!({}))
        .send()
        .expect("POST /api/plugins/{id}/test")
        .json()
        .expect("parse test json");
    assert_eq!(http_test_dsh["ok"], true, "HTTP plugin test failed: {http_test_dsh}");
    assert_eq!(http_test_dsh["render_modes"], json!(["dsh_cordis"]));

    let daemon_test_html = dispatch_command(
        &store,
        &suite,
        "plugin_test",
        &json!({ "id": "research-board" }),
    )
    .expect("daemon plugin_test");
    assert_eq!(daemon_test_html["ok"], true);
    assert_eq!(daemon_test_html["render_modes"], json!(["html"]));

    // 7. Verify `GET /api/plugins/pages` & Daemon `plugin_pages_list` return both pages with correct `render_mode`.
    let http_pages: Value = client
        .get(format!("{base_url}/api/plugins/pages"))
        .send()
        .expect("GET /api/plugins/pages")
        .json()
        .expect("parse pages json");
    assert_eq!(http_pages["ok"], true);
    let pages_arr = http_pages["pages"].as_array().expect("pages array");
    let html_page = pages_arr
        .iter()
        .find(|p| p["id"] == "research-board:board")
        .expect("research-board:board page missing");
    assert_eq!(html_page["render_mode"], "html");
    assert_eq!(html_page["title_i18n"]["zh-Hans"], "研究看板");

    let dsh_page = pages_arr
        .iter()
        .find(|p| p["id"] == format!("{dsh_plugin_id}:main"))
        .expect("dsh_cordis auto-discovered page missing");
    assert_eq!(dsh_page["render_mode"], "dsh_cordis");
    assert_eq!(dsh_page["title"], "Demo Harness Panel");
    assert_eq!(dsh_page["title_i18n"]["zh-Hans"], "演示面板");
    assert_eq!(dsh_page["sidebar"]["default_pinned"], true);
    assert_eq!(dsh_page["sidebar"]["order"], 50);

    let daemon_pages = dispatch_command(&store, &suite, "plugin_pages_list", &json!({}))
        .expect("daemon plugin_pages_list");
    assert_eq!(daemon_pages["pages"].as_array().unwrap().len(), 2);

    // 8. Verify `GET /api/plugins/pages?id=research-board:board` & Daemon `plugin_page_read` return HTML content and DSH launch descriptor.
    let html_doc: Value = client
        .get(format!("{base_url}/api/plugins/pages?id=research-board%3Aboard"))
        .header("Origin", &base_url)
        .send()
        .expect("GET /api/plugins/pages?id=research-board:board html")
        .json()
        .expect("parse html doc");
    assert!(
        html_doc["html"]
            .as_str()
            .unwrap_or("")
            .contains("<h1>Research Board</h1>"),
        "expected rendered html content: {html_doc}"
    );

    let dsh_doc = dispatch_command(
        &store,
        &suite,
        "plugin_page_read",
        &json!({ "id": format!("{dsh_plugin_id}:main") }),
    )
    .expect("daemon plugin_page_read dsh");
    assert_eq!(dsh_doc["render_mode"], "dsh_cordis");
    assert_eq!(dsh_doc["launch"]["install_package"], "@deepseek-ai/dsh");

    // 9. Verify `plugin_storage` isolation across HTTP RPC and Daemon.
    let set_a: Value = client
        .post(format!("{base_url}/api/plugins/research-board/rpc"))
        .header("Origin", &base_url)
        .json(&json!({ "method": "storage.set", "params": { "key": "secret_note", "value": "alpha-only" } }))
        .send()
        .expect("rpc storage.set")
        .json()
        .unwrap();
    assert_eq!(set_a["ok"], true);

    let get_a: Value = client
        .post(format!("{base_url}/api/plugins/research-board/rpc"))
        .header("Origin", &base_url)
        .json(&json!({ "method": "storage.get", "params": { "key": "secret_note" } }))
        .send()
        .expect("rpc storage.get A")
        .json()
        .unwrap();
    assert_eq!(get_a["value"], "alpha-only");

    let get_b = dispatch_command(
        &store,
        &suite,
        "plugin_storage_get",
        &json!({ "plugin_id": dsh_plugin_id, "key": "secret_note" }),
    )
    .expect("daemon plugin_storage_get B");
    assert!(get_b["value"].is_null(), "plugin storage must be isolated per plugin_id: {get_b}");

    let ctx_resp: Value = client
        .post(format!("{base_url}/api/plugins/research-board/rpc"))
        .header("Origin", &base_url)
        .json(&json!({ "method": "context.get" }))
        .send()
        .expect("rpc context.get")
        .json()
        .unwrap();
    assert_eq!(ctx_resp["ok"], true);
    assert_eq!(ctx_resp["context"]["plugin_id"], "research-board");

    // 10. Verify sidebar pin/order persistence via HTTP PATCH + Daemon.
    let patch_resp: Value = client
        .patch(format!(
            "{base_url}/api/plugins/pages/{dsh_plugin_id}%3Amain/sidebar"
        ))
        .header("Origin", &base_url)
        .json(&json!({ "pinned": false, "order": 5 }))
        .send()
        .expect("PATCH sidebar")
        .json()
        .unwrap();
    assert_eq!(patch_resp["ok"], true);
    assert_eq!(patch_resp["pinned"], false);
    assert_eq!(patch_resp["order"], 5);

    let pages_after_patch = dispatch_command(&store, &suite, "plugin_pages_list", &json!({}))
        .expect("daemon plugin_pages_list after sidebar patch");
    let sorted = pages_after_patch["pages"].as_array().unwrap();
    assert_eq!(
        sorted[0]["id"],
        format!("{dsh_plugin_id}:main"),
        "lower sidebar order (5 < 20) must sort first: {pages_after_patch}"
    );
    assert_eq!(sorted[0]["sidebar"]["pinned"], false);
    assert_eq!(sorted[0]["sidebar"]["order"], 5);

    // 11. Clean uninstall removes pages, staged dirs, and isolated plugin storage.
    let del_html = tool.execute(&ctx, json!({ "action": "delete", "id": "research-board" }));
    assert!(!del_html.is_error);
    let del_dsh = tool.execute(&ctx, json!({ "action": "delete", "id": dsh_plugin_id }));
    assert!(!del_dsh.is_error);

    let remaining_pages = dispatch_command(&store, &suite, "plugin_pages_list", &json!({}))
        .expect("daemon plugin_pages_list after uninstall");
    assert!(
        remaining_pages["pages"].as_array().unwrap().is_empty(),
        "uninstalled plugins must leave zero pages: {remaining_pages}"
    );
    let wiped_storage = dispatch_command(
        &store,
        &suite,
        "plugin_storage_get",
        &json!({ "plugin_id": "research-board", "key": "secret_note" }),
    )
    .expect("daemon plugin_storage_get after uninstall");
    assert!(
        wiped_storage["value"].is_null(),
        "uninstalling a plugin must wipe its isolated plugin_storage"
    );
    assert!(!ws_dir.join(".nola/plugins/research-board").exists());
    assert!(!ws_dir.join(".nola/plugins").join(dsh_plugin_id).exists());
}

#[test]
fn real_server_handshake_and_model_profile_tombstone_resurrection_e2e() {
    use nola_app::daemon::dispatch_command;
    use nola_modules::ModulesSuite;
    use nola_store::Store;
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::sync::Arc;
    use tempfile::TempDir;

    let dir = TempDir::new().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let db_path = dir.path().join("nola-v2.db");
    let home_dir = dir.path().join("home");
    fs::create_dir_all(&home_dir).unwrap();

    // 1. Spawn real `nola server --host 0.0.0.0 --port 0 --json` and verify LAN/wildcard handshake + live HTTP response.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_nola"));
    let mut child = Command::new(&bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "--project",
            ws.to_str().unwrap(),
            "server",
            "--host",
            "0.0.0.0",
            "--port",
            "0",
            "--json",
        ])
        .env("HOME", &home_dir)
        .env("XDG_CONFIG_HOME", home_dir.join(".config"))
        .env("XDG_DATA_HOME", home_dir.join(".local/share"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nola server");

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut handshake_line = String::new();
    let read_n = reader.read_line(&mut handshake_line).expect("read server handshake line");
    assert!(read_n > 0, "nola server exited without printing handshake JSON");
    let hs: Value = serde_json::from_str(handshake_line.trim())
        .unwrap_or_else(|e| panic!("invalid server handshake JSON `{handshake_line}`: {e}"));
    assert_eq!(hs["type"], "server.started");
    assert_eq!(hs["protocol_version"], 1);
    assert_eq!(hs["bind_host"], "0.0.0.0");
    let origin = hs["origin"].as_str().expect("handshake origin");
    assert!(origin.starts_with("http://"), "unexpected origin: {origin}");
    let client_api = hs["client_api"].as_str().expect("handshake client_api");
    assert!(client_api.ends_with("/api/mobile"), "unexpected client_api: {client_api}");
    assert!(!hs["host_id"].as_str().unwrap_or("").is_empty());
    let token = hs["access_token"].as_str().expect("handshake access_token");
    assert!(!token.is_empty());

    // Live authenticated health/settings probe against the spawned server.
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let probe = client
        .get(format!("{client_api}/agent/settings"))
        .bearer_auth(token)
        .send()
        .expect("GET /api/mobile/agent/settings on live nola server");
    assert_eq!(probe.status().as_u16(), 200);

    let _ = child.kill();
    let _ = child.wait();

    // 2. Real Core model_profile soft-delete tombstone resurrection (`upsert_profile` + `replace_profiles` + stale CAS guard).
    let store = Store::open(&db_path).expect("open v2 store");
    let suite = Arc::new(ModulesSuite::new(store.clone(), ws.clone(), Some(home_dir)));
    let profile_id = "web-backend:local-host";
    let make_profile = |rev: u64, url: &str| {
        json!({
            "id": profile_id,
            "provider": "web",
            "runtime": "web_backend",
            "display_name": "Mac Host",
            "model_name": "local-host",
            "source_json": json!({"baseURL": url}).to_string(),
            "parameters_json": "{}",
            "selected": true,
            "enabled": true,
            "revision": rev
        })
    };

    let run_model_domain = |payload: Value| dispatch_command(&store, &suite, "model", &payload);

    let extract_rev = |v: &Value| {
        v["committed_revision"]
            .as_u64()
            .or_else(|| v["revision"].as_u64())
            .or_else(|| v["profile"]["revision"].as_u64())
            .unwrap_or_else(|| panic!("expected revision in response: {v}"))
    };

    // Initial create (expected_revision = 0 -> revision 1).
    let created = run_model_domain(json!({
        "type": "upsert_profile",
        "expected_revision": 0,
        "input": make_profile(0, "http://192.168.1.10:5001")
    }))
    .expect("initial upsert_profile");
    let rev1 = extract_rev(&created);
    assert_eq!(rev1, 1);

    // Update (expected_revision = 1 -> revision 2).
    let updated = run_model_domain(json!({
        "type": "upsert_profile",
        "expected_revision": rev1,
        "input": make_profile(rev1, "http://192.168.1.11:5001")
    }))
    .expect("second upsert_profile");
    let rev2 = extract_rev(&updated);
    assert_eq!(rev2, 2);

    // Soft-delete (revision -> 3, deleted_at_ms != null).
    let deleted = run_model_domain(json!({ "type": "delete_profile", "id": profile_id }))
        .expect("delete_profile");
    assert_eq!(deleted, json!(true));

    // `get_profile` hides soft-deleted tombstones (returns null).
    let gone = run_model_domain(json!({ "type": "get_profile", "id": profile_id }))
        .expect("get_profile after delete");
    assert!(gone.is_null(), "soft-deleted profile must return null from get_profile: {gone}");

    // Stale non-zero expected_revision against tombstone MUST still fail with revision_conflict.
    let stale_err = run_model_domain(json!({
        "type": "upsert_profile",
        "expected_revision": 2,
        "input": make_profile(2, "http://192.168.1.12:5001")
    }))
    .expect_err("stale non-zero revision must fail CAS");
    assert_eq!(stale_err.0, "revision_conflict");

    // Reconnecting client sees `get_profile == null` and passes `expected_revision = 0` -> MUST resurrect cleanly!
    let resurrected = run_model_domain(json!({
        "type": "upsert_profile",
        "expected_revision": 0,
        "input": make_profile(0, "http://192.168.1.20:5001")
    }))
    .expect("resurrect soft-deleted profile with expected_revision = 0");
    let rev4 = extract_rev(&resurrected);
    assert_eq!(rev4, 4, "resurrection must monotonically advance revision beyond tombstone: {resurrected}");
    let reloaded = run_model_domain(json!({ "type": "get_profile", "id": profile_id }))
        .expect("get_profile after resurrection");
    assert_eq!(reloaded["revision"].as_u64(), Some(4));
    assert!(reloaded["deleted_at_ms"].is_null());

    // Delete again and verify `replace_profiles` also resurrects tombstones cleanly.
    let _ = run_model_domain(json!({ "type": "delete_profile", "id": profile_id }))
        .expect("second delete_profile");
    let replaced = run_model_domain(json!({
        "type": "replace_profiles",
        "provider": "web",
        "runtime": "web_backend",
        "expected_revisions": {},
        "profiles": [make_profile(0, "http://192.168.1.30:5001")]
    }))
    .expect("replace_profiles must resurrect soft-deleted tombstone");
    assert_eq!(replaced["ok"], true);
    assert_eq!(replaced["count"], 1);
    let rev6 = replaced["profiles"][0]["revision"].as_u64().unwrap();
    assert!(rev6 > rev4, "replace_profiles resurrection must advance revision: {replaced}");
}

#[test]
fn real_core_glob_hidden_worktree_temp_and_workspace_auto_policy_e2e() {
    use nola_engine::EffectivePolicy;
    use nola_tools::{ToolContext, ToolRegistry};
    use nola_types::{CapabilityDomain, PermissionAction, PermissionProfile, ToolSchema, ToolSpec, ToolTier};
    use std::fs;
    use tempfile::TempDir;

    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let sub = repo.join("scripts");
    fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    fs::create_dir_all(&sub).unwrap();
    fs::write(repo.join(".gitignore"), "/.github/\n").unwrap();
    fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n").unwrap();

    // Initialize a real git repo with one commit so `git worktree_create` and `set_workspace` run on real git.
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "Nola")
            .env("GIT_AUTHOR_EMAIL", "nola@example.com")
            .env("GIT_COMMITTER_NAME", "Nola")
            .env("GIT_COMMITTER_EMAIL", "nola@example.com")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["add", ".gitignore"]);
    run_git(&["commit", "-m", "init"]);

    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(&repo);

    // 1. `glob` with explicit gitignored prefix `.github/workflows/*` finds ci.yml instead of 0 files.
    let glob_res = reg
        .get("glob")
        .unwrap()
        .execute(&ctx, json!({ "pattern": ".github/workflows/*" }));
    assert!(!glob_res.is_error, "glob failed: {:?}", glob_res.payload);
    let files = glob_res.payload.to_model_value()["files"].as_array().cloned().unwrap_or_default();
    assert!(
        files.iter().any(|v| v.as_str() == Some(".github/workflows/ci.yml")),
        "expected .github/workflows/ci.yml in glob output, got {files:?}"
    );

    // 2. `git worktree_create` into `/tmp/...` with both `worktree_path` and `target` start-point succeeds!
    let wt_dir = std::env::temp_dir().join(format!("nola-wt-e2e-{}", nola_types::new_id()));
    let wt_res = reg.get("git").unwrap().execute(
        &ctx,
        json!({
            "action": "worktree_create",
            "worktree_path": wt_dir.to_string_lossy(),
            "branch": "wt-e2e-branch",
            "target": "main"
        }),
    );
    assert!(!wt_res.is_error, "git worktree_create into temp dir failed: {:?}", wt_res.payload);
    assert!(wt_dir.join(".gitignore").is_file());
    let rm_res = reg.get("git").unwrap().execute(
        &ctx,
        json!({ "action": "worktree_remove", "worktree_path": wt_dir.to_string_lossy(), "force": true }),
    );
    assert!(!rm_res.is_error, "git worktree_remove failed: {:?}", rm_res.payload);

    // 3. Core `workspace_auto` policy checks: enclosing git root `set_workspace`, readonly `git fetch`, `multi_edit_file`, `browser click`, while keeping `delete_file` & `git push` gated!
    let policy = EffectivePolicy::load(&sub, None, true, Some(PermissionProfile::WorkspaceAuto), true);
    let spec = |name: &str, domain: CapabilityDomain| ToolSpec {
        schema: ToolSchema { name: name.into(), description: String::new(), parameters: json!({}) },
        tier: ToolTier::Core,
        domain,
        read_only: false,
    };

    assert_eq!(
        policy.evaluate(&spec("set_workspace", CapabilityDomain::System), &json!({"path": repo.to_string_lossy()}), &sub).action,
        PermissionAction::Allow,
        "workspace_auto must allow set_workspace up to enclosing git root"
    );
    assert_eq!(
        policy.evaluate(&spec("bash", CapabilityDomain::Process), &json!({"command": "git fetch origin main", "require_escalated": true}), &sub).action,
        PermissionAction::Allow,
        "workspace_auto must allow read-only remote git fetch"
    );
    assert_eq!(
        policy.evaluate(&spec("bash", CapabilityDomain::Process), &json!({"command": "git push origin main", "require_escalated": true}), &sub).action,
        PermissionAction::Ask,
        "workspace_auto must still require approval for git push"
    );
    assert_eq!(
        policy.evaluate(&spec("multi_edit_file", CapabilityDomain::FilesWrite), &json!({"path": "a.txt", "edits": []}), &sub).action,
        PermissionAction::Allow,
        "workspace_auto must allow in-workspace multi_edit_file"
    );
    assert_eq!(
        policy.evaluate(&spec("browser", CapabilityDomain::Browser), &json!({"action": "click", "selector": "#ok"}), &sub).action,
        PermissionAction::Allow,
        "workspace_auto must allow interactive browser click"
    );
    assert_eq!(
        policy.evaluate(&spec("delete_file", CapabilityDomain::FilesWrite), &json!({"path": "a.txt"}), &sub).action,
        PermissionAction::Ask,
        "workspace_auto must still gate delete_file"
    );
}

#[test]
fn real_core_message_queue_steer_now_and_cli_sessions_table_e2e() {
    use nola_app::daemon::dispatch_command;
    use nola_store::Store;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("nola-queue-e2e.db");
    let store = Store::open(&db_path).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_path_buf(), None);
    let conv_id = "conv-queue-e2e";

    // 1. Enqueue two messages in FIFO order
    let r1 = dispatch_command(
        &store,
        &suite,
        "conversation_queue_enqueue",
        &json!({ "conversation_id": conv_id, "content": "First queued task", "mode": "queue" }),
    )
    .expect("enqueue first");
    let id1 = r1["item"]["id"].as_str().expect("item 1 id").to_string();
    assert_eq!(r1["queued_messages"].as_array().unwrap().len(), 1);

    let r2 = dispatch_command(
        &store,
        &suite,
        "conversation_queue_enqueue",
        &json!({ "conversation_id": conv_id, "content": "Urgent steer task", "mode": "queue" }),
    )
    .expect("enqueue second");
    let id2 = r2["item"]["id"].as_str().expect("item 2 id").to_string();
    assert_eq!(r2["queued_messages"].as_array().unwrap().len(), 2);

    // 2. Runtime snapshot exposes queued_messages
    let snap = dispatch_command(
        &store,
        &suite,
        "conversation_runtime_snapshot",
        &json!({ "conversation_id": conv_id }),
    )
    .expect("runtime snapshot");
    let snap_q = snap["queued_messages"].as_array().expect("queued_messages array");
    assert_eq!(snap_q.len(), 2);
    assert_eq!(snap_q[0]["id"], id1);
    assert_eq!(snap_q[1]["id"], id2);

    // 3. Steer second item to front (mode becomes "steer")
    let steer = dispatch_command(
        &store,
        &suite,
        "conversation_queue_steer_now",
        &json!({ "conversation_id": conv_id, "item_id": id2 }),
    )
    .expect("steer second item");
    let steer_q = steer["queued_messages"].as_array().expect("steer queue");
    assert_eq!(steer_q[0]["id"], id2);
    assert_eq!(steer_q[0]["mode"], "steer");
    assert_eq!(steer_q[1]["id"], id1);

    // 4. Pop next returns steered item first
    let popped = dispatch_command(
        &store,
        &suite,
        "conversation_queue_pop",
        &json!({ "conversation_id": conv_id }),
    )
    .expect("pop steered item");
    assert_eq!(popped["item"]["id"], id2);
    assert_eq!(popped["queued_messages"].as_array().unwrap().len(), 1);

    // 5. Remove remaining item
    let removed = dispatch_command(
        &store,
        &suite,
        "conversation_queue_remove",
        &json!({ "conversation_id": conv_id, "item_id": id1 }),
    )
    .expect("remove remaining item");
    assert_eq!(removed["queued_messages"].as_array().unwrap().len(), 0);

    // 6. Real `nola sessions` table formatting with multiple SQLite sessions
    let home = tmp.path().join("home");
    let data_dir = home.join(".nola");
    std::fs::create_dir_all(&data_dir).expect("create .nola");
    let cli_db = data_dir.join("nola.db");
    let cli_store = Store::open(&cli_db).expect("open cli store");
    let now = 1_700_000_000_000i64;
    cli_store
        .upsert_session(&nola_types::Session {
            id: "sess-alpha".into(),
            title: "Alpha Architecture Review".into(),
            workspace_root: tmp.path().to_string_lossy().to_string(),
            model_connection: Some("openai".into()),
            model_id: Some("gpt-5.4".into()),
            created_at_ms: now,
            updated_at_ms: now + 1000,
        })
        .expect("insert sess-alpha");
    cli_store
        .upsert_session(&nola_types::Session {
            id: "sess-beta".into(),
            title: "Beta Queue Spec".into(),
            workspace_root: tmp.path().to_string_lossy().to_string(),
            model_connection: Some("anthropic".into()),
            model_id: Some("claude-sonnet-4-6".into()),
            created_at_ms: now,
            updated_at_ms: now + 2000,
        })
        .expect("insert sess-beta");
    drop(cli_store);

    let out = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["--db", cli_db.to_str().unwrap(), "sessions", "list", "--limit", "10"])
        .env("HOME", &home)
        .output()
        .expect("run nola sessions");
    assert!(out.status.success(), "nola sessions failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("ID") && stdout.contains("MSGS") && stdout.contains("MODEL") && stdout.contains("TITLE"), "expected table header, got:\n{stdout}");
    assert!(stdout.contains("sess-alp") && stdout.contains("Alpha Architecture Review"), "missing sess-alpha in:\n{stdout}");
    assert!(stdout.contains("sess-bet") && stdout.contains("Beta Queue Spec"), "missing sess-beta in:\n{stdout}");
}

#[test]
fn real_e2e_gemini_wire_schema_sanitization_thinking_and_probe() {
    use nola_llm::{adapter_for, LlmClient};
    use nola_types::{
        FrozenSystemBlock, GenerationParams, HistoryMessage, ModelCapabilities, ModelProtocol,
        ModelRouteConfig, StructuredModelRequest,
    };

    fn assert_strict_gemini_schema(node: &Value, path: &str) {
        let obj = node
            .as_object()
            .unwrap_or_else(|| panic!("{path}: schema must be JSON object, got {node}"));
        for forbidden in [
            "additionalProperties",
            "$schema",
            "$id",
            "default",
            "const",
            "oneOf",
            "x-nola-read-only",
        ] {
            assert!(
                !obj.contains_key(forbidden),
                "{path}: forbidden Gemini schema key `{forbidden}` present in {node}"
            );
        }
        let typ = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{path}: missing string `type` in {node}"));
        if typ.eq_ignore_ascii_case("object") {
            let props = obj
                .get("properties")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("{path}: OBJECT schema missing `properties`: {node}"));
            assert!(
                !props.is_empty(),
                "{path}: OBJECT schema has empty `properties`: {node}"
            );
            for (k, v) in props {
                assert_strict_gemini_schema(v, &format!("{path}.properties.{k}"));
            }
            if let Some(req) = obj.get("required").and_then(Value::as_array) {
                for r in req {
                    let key = r.as_str().expect("required key string");
                    assert!(
                        props.contains_key(key),
                        "{path}: required key `{key}` missing from properties"
                    );
                }
            }
        } else if typ.eq_ignore_ascii_case("array") {
            let items = obj
                .get("items")
                .unwrap_or_else(|| panic!("{path}: ARRAY schema missing `items`: {node}"));
            assert_strict_gemini_schema(items, &format!("{path}.items"));
        }
    }

    // 1. Validate EVERY real built-in Nola tool schema through GeminiAdapter.
    use nola_store::Store;
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("gemini.db");
    let store = Store::open(&db).expect("open store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_path_buf(), None));
    let mut registry = nola_tools::ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut registry);
    let tools: Vec<nola_types::ToolSchema> = registry
        .all_specs()
        .into_iter()
        .map(|s| s.schema)
        .collect();
    assert!(!tools.is_empty(), "expected real built-in tools");

    let adapter = adapter_for(ModelProtocol::Gemini);
    let mut caps = ModelCapabilities::default();
    caps.tool_calls = true;
    caps.reasoning = true;

    let route_3_pro = ModelRouteConfig {
        connection_id: "gemini".into(),
        endpoint: "https://generativelanguage.googleapis.com/v1beta".into(),
        protocol: ModelProtocol::Gemini,
        api_key: "test-key".into(),
        model: "gemini-3-pro-preview".into(),
        context_window: 1_000_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: Some("minimal".into()),
        prompt_cache_key: None,
        capabilities: caps.clone(),
        headers: Default::default(),
    };
    let req = StructuredModelRequest {
        frozen_system_prefix: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "You are Nola.".into(),
        }],
        prefix_stable_tools: tools,
        history: vec![HistoryMessage::User {
            content: "Hello".into(),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: 4096,
        json_schema: None,
    };

    let built = adapter
        .build_request_with_params(&route_3_pro, &req, &GenerationParams::default(), true)
        .expect("build gemini-3-pro request");
    assert_eq!(
        built.url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-3-pro-preview:streamGenerateContent?alt=sse"
    );
    // gemini-3-pro does NOT support MINIMAL; must clamp to LOW.
    assert_eq!(
        built.body.pointer("/generationConfig/thinkingConfig/thinkingLevel"),
        Some(&json!("LOW")),
        "gemini-3-pro must not emit MINIMAL thinkingLevel: {}",
        built.body["generationConfig"]
    );
    let decls = built
        .body
        .pointer("/tools/0/functionDeclarations")
        .and_then(Value::as_array)
        .expect("functionDeclarations");
    assert!(!decls.is_empty());
    for decl in decls {
        let name = decl["name"].as_str().unwrap_or("<unnamed>");
        if let Some(params) = decl.get("parameters") {
            assert_strict_gemini_schema(params, &format!("tool:{name}.parameters"));
        }
    }

    // 2. Non-thinking Gemini 2.0 Flash must NOT emit thinkingConfig even when capabilities.reasoning is true.
    let mut route_20_flash = route_3_pro.clone();
    route_20_flash.model = "gemini-2.0-flash".into();
    let built_20 = adapter
        .build_request_with_params(&route_20_flash, &req, &GenerationParams::default(), false)
        .expect("build gemini-2.0-flash request");
    assert!(
        built_20.body.pointer("/generationConfig/thinkingConfig").is_none(),
        "gemini-2.0-flash must not emit thinkingConfig: {}",
        built_20.body["generationConfig"]
    );

    // 3. Real local HTTP server validating Gemini v1beta SSE streaming + x-goog-api-key header + functionCall + thoughtSignature.
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind gemini http server");
    let addr = server.server_addr().to_ip().expect("ip addr");
    let handle = std::thread::spawn(move || {
        for _ in 0..2 {
            let mut request = server.recv().expect("recv gemini request");
            let has_key = request
                .headers()
                .iter()
                .any(|h| h.field.equiv("x-goog-api-key") && h.value.as_str() == "real-gemini-key");
            assert!(has_key, "missing x-goog-api-key header");
            let mut body_str = String::new();
            request.as_reader().read_to_string(&mut body_str).expect("read body");
            let body_json: Value = serde_json::from_str(&body_str).expect("parse json");
            if let Some(decls) = body_json.pointer("/tools/0/functionDeclarations").and_then(Value::as_array) {
                for d in decls {
                    if let Some(p) = d.get("parameters") {
                        assert_strict_gemini_schema(p, "server-checked");
                    }
                }
            }
            if request.url().contains(":streamGenerateContent?alt=sse") {
                let sse = concat!(
                    "data: {\"responseId\":\"resp_g1\",\"modelVersion\":\"gemini-2.5-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Thinking...\",\"thought\":true}]}}]}\n\n",
                    "data: {\"responseId\":\"resp_g1\",\"modelVersion\":\"gemini-2.5-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"OK from Gemini\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":20,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3}}\n\n"
                );
                let resp = tiny_http::Response::from_string(sse).with_header(
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/event-stream"[..]).unwrap(),
                );
                request.respond(resp).expect("respond sse");
            } else {
                let json_body = json!({
                    "responseId": "resp_g2",
                    "modelVersion": "gemini-2.5-pro",
                    "candidates": [{
                        "content": { "role": "model", "parts": [{ "text": "OK" }] },
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": { "promptTokenCount": 10, "candidatesTokenCount": 2 }
                })
                .to_string();
                let resp = tiny_http::Response::from_string(json_body).with_header(
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap(),
                );
                request.respond(resp).expect("respond json");
            }
        }
    });

    let mut live_route = route_3_pro.clone();
    live_route.endpoint = format!("http://{addr}/v1beta");
    live_route.api_key = "real-gemini-key".into();
    live_route.model = "gemini-2.5-pro".into();
    let client = LlmClient::new(30).expect("llm client").with_max_retries(0);
    let mut streamed = String::new();
    let sse_resp = client
        .complete(&live_route, &req, true, &mut |delta| {
            if let nola_types::ModelStreamDelta::Text(t) = delta {
                streamed.push_str(&t);
            }
        })
        .expect("gemini SSE complete");
    assert_eq!(sse_resp.content, "OK from Gemini");
    assert_eq!(streamed, "OK from Gemini");
    assert_eq!(sse_resp.reasoning.as_deref(), Some("Thinking..."));
    assert_eq!(sse_resp.usage.reasoning_tokens, 3);

    // Non-streaming generateContent probe path
    let mut noop = |_| {};
    let non_stream_resp = client
        .complete(&live_route, &req, false, &mut noop)
        .expect("gemini non-stream complete");
    assert_eq!(non_stream_resp.content, "OK");
    handle.join().expect("server thread");
}

#[test]
fn real_e2e_background_tasks_no_deadlock_or_hang_on_check_and_stop() {
    use nola_engine::subagents::{SubagentManager, SubagentTaskSnapshot, TaskStatus};
    use nola_store::Store;
    use nola_tools::{ToolContext, ToolRegistry};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("bg-tasks.db");
    let store = Store::open(&db).expect("open store");
    let registry = ToolRegistry::with_builtin_tools();
    let shell = Arc::new(nola_tools::ShellExecutionPipeline::default());
    let mut ctx = ToolContext::new(tmp.path().to_path_buf());
    ctx.session_id = "bg-e2e-session".into();
    ctx.shell = Arc::clone(&shell);

    // 1. Background process that closes stdout/stderr immediately while staying alive:
    //    previously deadlocked `bash_control(stop)` because watcher held `child` lock across `wait()`.
    let start_closed = registry.execute(
        "bash",
        &ctx,
        json!({
            "command": "exec >/dev/null 2>&1; sleep 30",
            "background": true,
            "expected_duration_secs": 30
        }),
    );
    assert!(!start_closed.is_error, "spawn closed-pipe bg job failed: {:?}", start_closed.payload);
    let job1 = start_closed.payload.to_model_value()["job_id"]
        .as_str()
        .expect("job1 id")
        .to_string();

    // Give the process 150ms to close its FDs so the old watcher would have entered blocking `wait()`.
    std::thread::sleep(Duration::from_millis(150));

    let t_status = Instant::now();
    let status1 = registry.execute(
        "bash_control",
        &ctx,
        json!({ "action": "status", "job_id": &job1 }),
    );
    assert!(!status1.is_error, "status1 failed: {:?}", status1.payload);
    assert!(
        t_status.elapsed() < Duration::from_secs(2),
        "status on closed-pipe bg job took too long: {:?}",
        t_status.elapsed()
    );
    assert_eq!(status1.payload.to_model_value()["running"], json!(true));

    let t_stop = Instant::now();
    let stop1 = registry.execute(
        "bash_control",
        &ctx,
        json!({ "action": "stop", "job_id": &job1 }),
    );
    assert!(!stop1.is_error, "stop1 failed: {:?}", stop1.payload);
    assert!(
        t_stop.elapsed() < Duration::from_secs(3),
        "stop on closed-pipe bg job deadlocked/took too long: {:?}",
        t_stop.elapsed()
    );
    assert_eq!(stop1.payload.to_model_value()["running"], json!(false));

    // 2. Background command that spawns a grandchild inheriting stdout/stderr and then exits:
    //    previously hung `bash_control(wait)` forever because `readers.join()` waited for grandchild EOF.
    let start_grandchild = registry.execute(
        "bash",
        &ctx,
        json!({
            "command": "sleep 30 & echo bg_parent_done",
            "background": true,
            "expected_duration_secs": 10
        }),
    );
    assert!(!start_grandchild.is_error, "spawn grandchild bg job failed: {:?}", start_grandchild.payload);
    let job2 = start_grandchild.payload.to_model_value()["job_id"]
        .as_str()
        .expect("job2 id")
        .to_string();

    let t_wait = Instant::now();
    let wait2 = registry.execute(
        "bash_control",
        &ctx,
        json!({ "action": "wait", "job_id": &job2, "wait_ms": 10000 }),
    );
    assert!(!wait2.is_error, "wait2 failed: {:?}", wait2.payload);
    assert!(
        t_wait.elapsed() < Duration::from_secs(3),
        "wait on exited bg job with grandchild hung: {:?}",
        t_wait.elapsed()
    );
    let w2_val = wait2.payload.to_model_value();
    assert_eq!(w2_val["running"], json!(false));
    assert_eq!(w2_val["exit_code"], json!(0));
    assert!(
        w2_val["stdout"].as_str().unwrap_or("").contains("bg_parent_done"),
        "expected stdout output, got: {w2_val}"
    );
    shell.close_for_conversation("bg-e2e-session");

    // 3. Orphaned Running durable_task in SQLite:
    //    previously hung SubagentManager::wait for the full timeout_ms.
    let orphan_id = "sub_orphan_e2e_1";
    let orphan = SubagentTaskSnapshot {
        task_id: orphan_id.into(),
        role: "researcher".into(),
        session_id: "sub_sess_orphan".into(),
        status: TaskStatus::Running,
        cancelling: false,
        output: String::new(),
        error: None,
        steps: 1,
        started_at_ms: 1_700_000_000_000,
        ended_at_ms: None,
        worktree_path: None,
        branch: None,
        parent_session_id: Some("bg-e2e-session".into()),
        parent_task_id: None,
        prompt_summary: Some("orphan test".into()),
        model: None,
        active_tool: None,
        last_event_summary: None,
    };
    store
        .put_module_record("durable_task", orphan_id, &orphan)
        .expect("persist orphan durable_task");

    let caller: Arc<dyn nola_engine::ModelCaller> =
        Arc::new(nola_engine::HttpModelCaller::new(5).expect("http caller"));
    let mgr = SubagentManager::new(store.clone(), caller);
    let t_orphan = Instant::now();
    let waited_orphan = mgr.wait(orphan_id, 60_000).expect("wait orphan");
    assert!(
        t_orphan.elapsed() < Duration::from_secs(2),
        "wait on orphaned durable_task hung: {:?}",
        t_orphan.elapsed()
    );
    assert_eq!(waited_orphan.status, TaskStatus::Interrupted);
}

#[test]
fn real_e2e_universal_model_provider_plugin_builder_skill_and_steer_slot_handoff() {
    use nola_app::daemon::dispatch_command;
    use nola_engine::ConversationRuntime;
    use nola_store::Store;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("plugin-provider.db");
    let store = Store::open(&db).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_path_buf(), None);

    // 1. Built-in `nola-plugin-builder` skill must be present out of the box.
    let builtins = nola_modules::skills::builtin_skills();
    assert!(
        builtins.iter().any(|s| s.name == "nola-plugin-builder"),
        "expected built-in nola-plugin-builder skill"
    );

    // 2. Scaffold a real universal model provider plugin in <workspace>/.nola/plugins/
    let plugin_dir = tmp.path().join(".nola/plugins/acme-gateway");
    std::fs::create_dir_all(&plugin_dir).expect("mkdir plugin dir");
    std::fs::write(
        plugin_dir.join("nola-plugin.json"),
        serde_json::to_string_pretty(&json!({
            "id": "acme-gateway",
            "name": "Acme Universal Gateway",
            "version": "1.0.0",
            "enabled": true,
            "providers": [
                {
                    "id": "acme-ai",
                    "name": "Acme AI",
                    "protocol": "chat_completions",
                    "endpoint": "https://api.acme.example/v1",
                    "api_key_env": "ACME_AI_KEY",
                    "default_model": "acme-pro-1",
                    "models": [
                        {
                            "id": "acme-pro-1",
                            "display_name": "Acme Pro 1",
                            "context_window": 200000,
                            "max_output_tokens": 16384,
                            "reasoning": true,
                            "tool_calls": true,
                            "vision": true
                        }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .expect("write nola-plugin.json");

    // 3. `plugin_test` validates the provider plugin cleanly.
    let test_res = dispatch_command(&store, &suite, "plugin_test", &json!({"id": "acme-gateway"}))
        .expect("plugin_test");
    assert_eq!(test_res["ok"], json!(true), "plugin_test failed: {test_res}");
    assert_eq!(test_res["providers"].as_array().unwrap().len(), 1);

    // 4. `plugin_model_providers_list` discovers it and `plugin_model_provider_activate` wires it into active config.
    let listed = dispatch_command(&store, &suite, "plugin_model_providers_list", &json!({}))
        .expect("plugin_model_providers_list");
    let providers = listed["providers"].as_array().expect("providers array");
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0]["id"], json!("acme-ai"));

    let activated = dispatch_command(
        &store,
        &suite,
        "plugin_model_provider_activate",
        &json!({"plugin_id": "acme-gateway", "provider_id": "acme-ai", "api_key": "sk-acme-test"}),
    )
    .expect("plugin_model_provider_activate");
    assert_eq!(activated["ok"], json!(true));
    assert_eq!(activated["connection_id"], json!("plugin:acme-gateway:acme-ai"));

    let active_cfg = nola_app::config::load_active_config(&store);
    let conn = active_cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == "plugin:acme-gateway:acme-ai")
        .expect("activated plugin connection in active config");
    assert_eq!(conn.endpoint, "https://api.acme.example/v1");
    assert_eq!(conn.protocol.as_deref(), Some("chat_completions"));
    assert_eq!(conn.models.len(), 1);
    assert_eq!(conn.models[0].id, "acme-pro-1");

    // 5. Steer Now turn-slot handoff: cancelling turn releases slot cleanly without spurious 409.
    let rt = Arc::new(ConversationRuntime::new());
    let flag1 = Arc::new(AtomicBool::new(false));
    assert!(rt.try_reserve_turn("conv-steer", Arc::clone(&flag1)));
    let (item, _, _) = rt
        .enqueue_message("conv-steer", "urgent follow-up".into(), "queue")
        .expect("enqueue");
    let (_, _, cancelled) = rt
        .steer_queued_message_now("conv-steer", &item.id)
        .expect("steer now");
    assert!(cancelled, "steer now must cancel active turn");

    let rt_bg = Arc::clone(&rt);
    let flag1_bg = Arc::clone(&flag1);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        rt_bg.release_turn_slot("conv-steer", &flag1_bg);
    });

    let flag2 = Arc::new(AtomicBool::new(false));
    assert!(
        rt.try_reserve_turn_wait_if_cancelling("conv-steer", Arc::clone(&flag2), Duration::from_secs(2)),
        "follow-up steered turn must acquire slot once cancelling turn exits"
    );
    rt.release_turn_slot("conv-steer", &flag2);
}

#[test]
fn real_core_slash_commands_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("slash-e2e.db");
    let ws = tmp.path().join("ws");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), Some(home.clone()));

    let listed = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_commands_list",
        &serde_json::json!({ "locale": "zh-Hans" }),
    )
    .expect("slash_commands_list");
    let cmds = listed["commands"].as_array().expect("commands array");
    assert!(cmds.len() >= 25, "expected full CLI-style slash command catalog, got {}", cmds.len());
    assert!(cmds.iter().any(|c| c["name"] == "/status"));
    assert!(cmds.iter().any(|c| c["name"] == "/thinking"));
    assert!(cmds.iter().any(|c| c["name"] == "/allow"));
    assert!(cmds.iter().any(|c| c["name"] == "/plan"));

    let conv_id = "conv-slash-e2e";
    let help = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "/help", "locale": "zh-Hans" }),
    )
    .expect("/help");
    assert_eq!(help["ok"], true);
    assert_eq!(help["kind"], "message");
    assert!(help["output"].as_str().unwrap_or("").contains("/status"));

    let thinking = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "/thinking high", "locale": "en" }),
    )
    .expect("/thinking high");
    assert_eq!(thinking["ok"], true);
    assert_eq!(thinking["state_changed"], true);

    let allow = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "/allow cautious", "locale": "en" }),
    )
    .expect("/allow cautious");
    assert_eq!(allow["ok"], true);
    assert_eq!(allow["state_changed"], true);

    let plan_on = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "/plan on", "locale": "en" }),
    )
    .expect("/plan on");
    assert_eq!(plan_on["ok"], true);
    assert_eq!(plan_on["state_changed"], true);

    let ctrl = nola_app::runtime_state::load_conversation_control_state(&store, conv_id);
    assert_eq!(ctrl.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(ctrl.permission_profile, "cautious");
    assert!(ctrl.plan_mode);

    let escaped = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "//not-a-command", "locale": "en" }),
    )
    .expect("//escaped");
    assert_eq!(escaped["ok"], true);
    assert_eq!(escaped["kind"], "prompt");
    assert_eq!(escaped["prompt"], "/not-a-command");

    let unknown = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "slash_command_execute",
        &serde_json::json!({ "conversation_id": conv_id, "input": "/nonexistent_cmd", "locale": "zh-Hans" }),
    )
    .expect("unknown slash command");
    assert_eq!(unknown["ok"], false);
    assert_eq!(unknown["kind"], "error");
    assert!(unknown["output"].as_str().unwrap_or("").contains("未知指令"));
}

#[test]
fn real_daemon_load_session_projection_with_durable_subagent_task_matches_canonical_schema() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("projection-subtask-e2e.db");
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None);
    let conv_id = "conv-subagent-proj-1";

    store
        .upsert_session(&nola_types::Session {
            id: conv_id.into(),
            title: "Subagent Progress Check".into(),
            workspace_root: ws.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        })
        .expect("create session");

    // Persist a durable subagent task WITHOUT any `session_projection:{id}` KV record.
    let task_id = "task_subagent_e2e_01";
    store
        .put_module_record(
            "subagent_task",
            task_id,
            &serde_json::json!({
                "id": task_id,
                "owner_session_id": conv_id,
                "session_id": format!("sub_{task_id}"),
                "kind": "agent",
                "state": "completed",
                "title": "Python Fibonacci Helper",
                "role": "Python Helper",
                "created_at_ms": 1_700_000_000_100i64
            }),
        )
        .expect("persist subagent_task");

    let proj = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "load_session_projection",
        &serde_json::json!({ "conversation_id": conv_id }),
    )
    .expect("load_session_projection");

    // Verify every canonical field required by MacCanonicalSessionProjection / iOS / Android decoders.
    assert_eq!(proj["conversation_id"], conv_id);
    assert_eq!(proj["source"], "local");
    assert!(proj["store_revision"].is_i64(), "store_revision missing: {proj}");
    assert!(proj["core_revision"].is_u64(), "core_revision missing: {proj}");
    assert!(proj["event_cursor"].is_u64(), "event_cursor missing: {proj}");
    assert!(
        proj["capability_catalog_revision"].is_u64(),
        "capability_catalog_revision missing: {proj}"
    );
    assert!(
        proj["checkpoint_created_at_ms"].is_u64(),
        "checkpoint_created_at_ms missing: {proj}"
    );
    for obj_key in [
        "conversation_projection",
        "task_projection",
        "goal_projection",
        "memory_projection",
        "memory_runtime_projection",
        "skill_runtime_projection",
        "permission_projection",
        "permission_rule_set",
        "context_usage",
    ] {
        assert!(proj[obj_key].is_object(), "{obj_key} must be object: {proj}");
    }
    let order = proj["task_projection"]["order"]
        .as_array()
        .expect("task_projection.order array");
    assert_eq!(order.len(), 1);
    assert_eq!(order[0], task_id);
    assert_eq!(
        proj["task_projection"]["tasks"][task_id]["title"],
        "Python Fibonacci Helper"
    );
    assert!(proj["context_usage"]["used_tokens"].is_u64());
    assert!(proj["context_usage"]["context_window_tokens"].is_u64());
    assert!(proj["context_usage"]["prompt_token_limit"].is_u64());
}

#[test]
fn real_all_four_external_agent_experts_resolve_via_core_without_fallback() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("external-experts-e2e.db");
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None);

    // Dispatching any daemon command registers Core's external expert runner hook.
    let _ = nola_app::daemon::dispatch_command(&store, &suite, "health", &serde_json::json!({}))
        .expect("daemon health");

    let parent_caller: std::sync::Arc<dyn nola_engine::ModelCaller> = std::sync::Arc::new(
        nola_engine::HttpModelCaller::new(30).expect("http caller"),
    );

    let make_base_route = || nola_types::ModelRouteConfig {
        connection_id: "nola-base".into(),
        endpoint: "https://api.openai.com/v1".into(),
        protocol: nola_types::ModelProtocol::OpenAiChat,
        api_key: String::new(),
        model: "gpt-4.1-mini".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: nola_types::ModelCapabilities::default(),
        headers: Default::default(),
    };

    for backend in ["codex", "claude_code", "antigravity", "opencode", "dsh"] {
        // 1. Top-level `execution_backend` setting (used by saved Nola experts).
        let settings_top = serde_json::json!({ "execution_backend": backend });
        let mut route = make_base_route();
        let resolved = nola_engine::expert_executor::resolve(
            &parent_caller,
            &store,
            &mut route,
            Some(&settings_top),
            None,
            &ws,
            true,
        );
        assert!(
            resolved.is_ok(),
            "external backend '{backend}' (top-level) must resolve via Core external runner, got: {:?}",
            resolved.err()
        );
        assert_eq!(
            route.connection_id, backend,
            "route must stay isolated to external backend '{backend}', never Nola fallback"
        );

        // 2. `defaults.expertExecutor` binding format.
        let settings_binding = serde_json::json!({
            "defaults": {
                "expertExecutor": {
                    "backend": backend
                }
            }
        });
        let mut route2 = make_base_route();
        let resolved2 = nola_engine::expert_executor::resolve(
            &parent_caller,
            &store,
            &mut route2,
            Some(&settings_binding),
            None,
            &ws,
            true,
        );
        assert!(
            resolved2.is_ok(),
            "external backend '{backend}' (defaults.expertExecutor) must resolve via Core external runner, got: {:?}",
            resolved2.err()
        );
        assert_eq!(route2.connection_id, backend);

        // 3. Offline / network_allowed=false must fail closed with `network_denied`.
        let mut route3 = make_base_route();
        let denied = nola_engine::expert_executor::resolve(
            &parent_caller,
            &store,
            &mut route3,
            Some(&settings_top),
            None,
            &ws,
            false,
        );
        assert_eq!(
            denied.err().as_deref(),
            Some("network_denied"),
            "external backend '{backend}' must reject when network_allowed=false"
        );
    }
}
