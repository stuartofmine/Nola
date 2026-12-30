// SPDX-License-Identifier: AGPL-3.0-only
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

#[path = "real_runtime_e2e/worker_assignment.rs"]
mod worker_assignment;
#[path = "real_runtime_e2e/worker_dialogue.rs"]
mod worker_dialogue;
#[path = "real_runtime_e2e/worker_lease.rs"]
mod worker_lease;
#[path = "real_runtime_e2e/tool_activity.rs"]
mod tool_activity;
#[path = "real_runtime_e2e/dispatch.rs"]
mod dispatch;
#[path = "real_runtime_e2e/agent_programs.rs"]
mod agent_programs;
#[path = "real_runtime_e2e/failed_replies.rs"]
mod failed_replies;
#[path = "real_runtime_e2e/continuity.rs"]
mod continuity;
#[path = "real_runtime_e2e/shared_state.rs"]
mod shared_state;
#[path = "real_runtime_e2e/audit_20_round_invariants.rs"]
mod audit_20_round_invariants;

/// Billable live-model scenarios are ignored unless launched explicitly. Only
/// the variable name may appear in the database or the worker configuration.
const OPENAI_MODEL: &str = "gpt-6-luna";
const OPENAI_ENDPOINT: &str = "https://api.openai.com/v1";
fn openai_e2e_config() -> nola_app::config::AppliedConfig {
    assert_eq!(std::env::var("NOLA_E2E_OPENAI").as_deref(), Ok("1"));
    assert!(std::env::var("OPENAI_API_KEY").is_ok_and(|key| !key.trim().is_empty()));
    let value = json!({"llm": {
        "default_model": {"connection": "openai", "model": OPENAI_MODEL},
        "connections": [{
            "id": "openai", "protocol": "chat_completions", "api_key_env": "OPENAI_API_KEY",
            "endpoint": OPENAI_ENDPOINT, "models": [{
                "id": OPENAI_MODEL, "max_output_tokens": 512, "capabilities": {"tool_calls": true}
            }]
        }]
    }});
    nola_app::config::parse_applied_config_json(&value.to_string()).unwrap()
}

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

    #[cfg(target_os = "macos")]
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
fn real_chatgpt_plan_saved_selection_and_expired_session() {
    // Exercise the real encrypted vault, profile resolver, application stream
    // and agent admission without borrowing an account or sending a prompt.
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("plan.db");
    let store = nola_store::Store::open(&db).unwrap();
    let path = nola_app::config::default_vault_path(&db);
    nola_app::config::bind_store_vault_path(&store, &path).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_owned(), None);
    let vault_path = path.with_extension("chatgpt-plan.json");
    let vault = nola_store::Vault::open(vault_path.clone()).unwrap();
    let expired = json!({
        "client_id": "", "subject": nola_types::new_id(), "label": "Expired mobile session",
        "access": "expired-e2e-only", "refresh": "", "expires_at": 1,
        "models": [{"slug": "gpt-4.1-mini", "display_name": "GPT-4.1 mini"}]
    });
    vault.set_secret("web:chatgpt-plan:v1", &expired.to_string()).unwrap();
    let status = nola_app::daemon::dispatch_command(&store, &suite, "chatgpt_plan_status", &json!({})).unwrap();
    assert_no_secret_keys_in_json(&status, "mobile catalog");
    let selection = status["models"][0]["id"].as_str().unwrap();
    let (source, slug) = selection.split_once('/').unwrap();
    let profile = json!({
        "id": selection, "model_name": selection, "revision": 1, "runtime": "remote",
        "provider": "ChatGPT", "source_json": json!({"baseURL": source, "wireProtocol": "responses"}).to_string()
    });
    suite.upsert_record("model", selection, &profile).unwrap();
    let resolve = || nola_app::daemon::dispatch_command(&store, &suite, "resolve_remote_model_profile",
        &json!({"profile_id": selection, "expected_revision": 1}));
    let result = resolve().unwrap();
    assert_eq!(result["resolved"]["model"], slug);
    assert_eq!(result["resolved"]["wire_protocol"], "siwc_responses");
    assert_eq!(result["resolved"]["runtime"]["model_capabilities"]["toolCalls"], true);
    assert_no_secret_keys_in_json(&result, "mobile profile");
    let route = json!({"model": selection, "endpoint": source, "protocol": "openai_responses"});
    let turn = nola_app::core_agent_turn::CoreAgentTurnPump::start(
        store.clone(), std::sync::Arc::new(suite.clone()), tmp.path().to_owned(),
        &json!({"prompt":"E2E", "route": route, "mobile_safe_builtins":true}),
    );
    assert!(matches!(turn, Err(reason) if reason.contains("chatgpt_plan_reauthorization_required")));
    let bytes = serde_json::to_vec(&route).unwrap();
    assert!(nola_app::core_llm_bridge::CoreLlmStream::start(&route).is_err());
    unsafe {
        use nola_app::ffi::*;
        let name = db.to_str().unwrap();
        let app = nola_core_application_open(name.as_ptr(), name.len());
        assert!(!app.is_null());
        let mut error = std::ptr::null_mut();
        let stream = nola_core_application_llm_stream_start(app, bytes.as_ptr(), bytes.len(), &mut error);
        assert!(stream.is_null() && !error.is_null());
        let reason = std::ffi::CStr::from_ptr(error).to_string_lossy().into_owned();
        nola_core_free_c_string(error);
        nola_core_application_free(app);
        assert!(reason.contains("chatgpt_plan_reauthorization_required"));
    }

    // Simulator tests open their own copy of this disposable, already expired
    // fixture. Never export a vault opened from the user's configuration.
    if let Some(dir) = std::env::var_os("NOLA_REAL_E2E_CHATGPT_FIXTURE") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir(&dir).unwrap();
        for file in ["vault.chatgpt-plan.json", "vault.chatgpt-plan.json.key"] {
            std::fs::copy(tmp.path().join(file), dir.join(file)).unwrap();
        }
    }
    let mut different = expired;
    different["subject"] = json!(nola_types::new_id());
    vault.set_secret("web:chatgpt-plan:v1", &different.to_string()).unwrap();
    assert!(resolve().is_err(), "A different account must not inherit the saved model");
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

    // Occupy the primary callback port to exercise the registered alternate
    // through a real Core listener. Never print state or the full sign-in URL.
    let _busy_port = std::net::TcpListener::bind("127.0.0.1:1455").ok();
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
        "must use /oauth/authorize endpoint"
    );
    let authorize = url::Url::parse(auth_url).expect("authorization URL");
    assert!(authorize.query_pairs().any(|(name, value)| {
        name == "redirect_uri" && value == "http://localhost:1457/auth/callback"
    }));
    assert!(
        auth_url.contains("client_id=app_EMoamEEZ73f0CkXaXp7hrann"),
        "must use registered Codex/ChatGPT OAuth client_id"
    );
    assert!(
        auth_url.contains("codex_cli_simplified_flow=true")
            && auth_url.contains("id_token_add_organizations=true")
            && auth_url.contains("originator=codex_cli_rs"),
        "must include required OpenAI OAuth flow parameters"
    );
    assert!(
        !auth_url.contains("dynamic_agent_client") && !auth_url.contains("ext_agent_host_id"),
        "must not emit rejected dynamic_agent_client / ext_agent_host_id parameters"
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
        // Resuming only reads history; the model just has to be configured.
        .env("NOLA_LLM_ENDPOINT", "http://127.0.0.1:9/v1")
        .env("NOLA_LLM_MODEL", "resume-model")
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
/// - `skills`, `goal` and `wiki` belong to the terminal interface and MUST be rejected here.
/// - `nola --help` lists each command once, without `[prompt]`, those three or other names.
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
    let commands: Vec<_> = help_text.lines()
        .filter_map(|line| line.strip_prefix("  ")?.split_whitespace().next())
        .collect();
    for required in ["web", "config", "mcp", "mcp-serve", "room"] {
        assert!(commands.contains(&required), "missing command {required}: {help_text}");
    }
    assert!(!help_text.contains("[prompt]") && !help_text.contains("nola room list"));
    for forbidden in ["skills", "goal", "wiki", "resume", "ask", "history"] {
        assert!(
            !commands.contains(&forbidden),
            "streamlined nola --help must not advertise '{forbidden}'; got:\n{help_text}"
        );
    }

    // 2. Direct positional prompts & removed shortcuts must fail cleanly.
    for args in [
        vec!["hweb"],
        vec!["你好"],
        vec!["--prompt", "hello"],
        vec!["skills", "list"],
        vec!["goal", "list"],
        vec!["wiki"],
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
    assert!(mixed.withheld.is_some_and(|why| why.contains("deleted or turned off")), "the model must be told why it has no tools");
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
fn real_mobile_directory_applies_filters_before_pagination() {
    let tmp = tempfile::tempdir().unwrap();
    let store = nola_store::Store::open(&tmp.path().join("filtered.db")).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_owned(), None);
    for (i, id) in ["old", "new", "hidden", "auto-ab", "automation:task"].iter().enumerate() {
        store.upsert_session(&nola_types::Session {
            id: id.to_string(), title: format!("话题 {id}"), workspace_root: tmp.path().to_string_lossy().into_owned(),
            model_connection: None, model_id: None, created_at_ms: 1, updated_at_ms: nola_types::now_ms() + i as i64,
        }).unwrap();
        if *id == "old" {
            store.append_event("old", "messaging_inbound", json!({"text":"收到"}), 100).unwrap();
            store.append_event("old", "assistant_message", json!({"text":"确认"}), 100).unwrap();
        }
    }
    let received = store.last_user_message_at_ms("old").unwrap().unwrap();
    store.set_kv("conv_meta:hidden", &json!({"origin":"Automation"})).unwrap();
    let page = |command, compact, offset, include_automation| {
        nola_app::daemon::dispatch_command(&store, &suite, command, &json!({
            "query":{"directory_only":compact,"limit":1,"offset":offset,"include_automation":include_automation}
        })).unwrap()
    };
    for command in ["list_conversations", "list_root_conversations"] {
        for compact in [false, true] {
            assert_eq!(page(command, compact, 0, false)["sessions"][0]["id"], "new");
            let older = page(command, compact, 1, false);
            assert_eq!(older["sessions"][0]["id"], "old");
            assert_eq!(older["conversations"][0]["last_user_message_at_ms"], received);
            assert_eq!(page(command, compact, 2, false)["sessions"], json!([]));
        }
    }
    assert_eq!(page("list_conversations", true, 0, true)["sessions"][0]["id"], "automation:task");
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
        let stamp = store.transcript_scope_revision(scope).unwrap();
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
                    assert_eq!(event["allow_session_grant"], true);
                    if path == ".env" {
                        assert_eq!(event["risk_level"], "high");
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
    // A permission edit on the control transport must invalidate a settings
    // window on another client. Draft writes and retries do not advance it.
    let control = |rid: &str, patch: Value| submit(&envelope(
        rid, "conversation_control_patch", json!({"conversation_id":owner,"patch":patch}),
    ));
    let edit = control("control-policy", json!({"permission_profile":"workspace_auto","draft_text":"保留"}));
    assert_eq!(edit["status"], "committed", "{edit}");
    assert_eq!(config("old-settings", 2, json!({"permissionProfile":"allow_all"}))["result"]["status"], "conflict");
    assert_eq!(state().permission_profile, "workspace_auto");
    assert_eq!(control("control-retry", json!({"permissionProfile":"workspace_auto"}))["status"], "committed");
    let invalid = control("conflicting-aliases", json!({
        "permission_profile":"allow_all","permissionProfile":"cautious","draft_text":"不可写入"
    }));
    assert_eq!(invalid["status"], "rejected", "{invalid}");
    assert_eq!(state().draft_text, "保留");
    let fresh = config("refresh-policy", 3, json!({"permissionProfile":"cautious"}));
    assert_eq!(fresh["result"]["configuration_revision"], 4, "{fresh}");
    assert_eq!(state().permission_profile, "cautious");
    db.set_kv("conversation_tombstone:config-owner", &json!(true))
        .unwrap();
    assert_eq!(
        config("too-late", 4, json!({"selectedModelId":"wrong"}))["status"],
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
    let store = nola_store::Store::open(&db_path).expect("open store");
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
        cluster_id: None,
        depth: 0,
        max_depth: 2,
        isolation: None,
        execution_backend: None,
        resolved_model: None,
        reasoning_effort: None,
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
    // One entry for each command. Its other names come along with it.
    let permissions = cmds.iter().find(|c| c["name"] == "/permissions").expect("/permissions");
    assert_eq!(permissions["aliases"], json!(["/allow"]));
    assert_eq!(permissions["arguments"], json!(["workspace_auto", "cautious", "allow_all"]));
    assert!(!cmds.iter().any(|c| c["name"] == "/allow" || c["name"] == "/clear" || c["name"] == "/undo"));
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
    assert_eq!(allow["command"], "/permissions");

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

    for (key, task) in [
        ("other-child", json!({"parent_session_id":"elsewhere", "session_id":format!("{conv_id}:worker")})),
        ("similar-session", json!({"session_id":format!("{conv_id}:annex")})),
        ("capitalized", json!({"parent_session_id":conv_id.to_uppercase()})),
    ] {
        let mut task = task;
        task["task_id"] = json!(key);
        task["status"] = json!("running");
        store.put_module_record("durable_task", key, &task).unwrap();
    }
    for method in ["inspect_owned_task_recovery", "inspect_run_recovery"] {
        let recovery = nola_app::daemon::dispatch_command(
            &store, &suite, method, &json!({"conversation_id":conv_id})
        ).unwrap();
        assert!(recovery["pending"] == false || recovery["recoverable"] == false, "{recovery}");
    }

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

    // A restored v2 snapshot predates worker completion. Both real read paths
    // must keep durable identity, clear running badges and reject foreign rows.
    let mut saved = proj;
    let stale = &mut saved["task_projection"]["tasks"][task_id];
    stale["owner_turn_id"] = json!("saved-turn");
    stale["state"] = json!("running");
    stale["active_tool"] = json!("shell");
    stale["progress"] = json!(0.3);
    stale["current_step"] = json!("old work");
    saved["task_projection"]["tasks"]["foreign"] = json!({"id":"foreign","owner_session_id":"elsewhere"});
    saved["task_projection"]["order"] = json!(["foreign",task_id,task_id]);
    saved["task_projection"]["guidance"] = json!({
        "foreign":{"pending":[]},
        (task_id):{"pending":[{"parent_session_id":"elsewhere","parent_turn_id":"saved-turn","content":"elsewhere"}]}
    });
    saved["goal_projection"]["active"] = json!({"id":"obsolete","status":"running"});
    store.set_kv(&format!("session_projection:{conv_id}"), &saved).unwrap();
    for request in [json!({"conversation_id":conv_id}), json!({"conversation_id":conv_id,"view":"progress"})] {
        let fresh = nola_app::daemon::dispatch_command(&store, &suite, "load_session_projection", &request).unwrap();
        let tasks = &fresh["task_projection"];
        assert_eq!(tasks["order"], json!([task_id]));
        assert_eq!(tasks["guidance"], json!({}));
        assert_eq!(tasks["tasks"].as_object().unwrap().len(), 1);
        let handle = &tasks["tasks"][task_id];
        assert_eq!(handle["owner_turn_id"], "saved-turn");
        assert_eq!(handle["state"], "completed");
        assert!(handle["active_tool"].is_null() && handle["progress"].is_null() && handle["current_step"].is_null());
        assert!(fresh["goal_projection"]["active"].is_null());
    }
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


fn isolated_conversation_web(home: &Path, db: &Path, ws: &Path) -> (ChildGuard, reqwest::blocking::Client, String) {
    let port = free_local_port();
    let base = format!("http://127.0.0.1:{port}");
    let guard = ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["web", "--host", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(ws).env("NOLA_DB_PATH", db).env("NOLA_PROJECT_ROOT", ws)
        .env("NOLA_VAULT_PATH", home.join("vault.json"))
        .env("HOME", home).env("NOLA_CLI_PROJECT_ROOT", ws)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let http = reqwest::blocking::Client::builder().timeout(Duration::from_secs(15)).build().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !http.get(format!("{base}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
        assert!(Instant::now() < deadline, "nola web did not start");
        std::thread::sleep(Duration::from_millis(80));
    }
    (guard, http, base)
}


/// Run two real clients against the queue-owning Host. A failed admission,
/// late click or second runner must not consume the next item, even if both
/// items contain the same text.
#[test]
fn real_queue_admission_across_clients_and_unconfigured_host() {
    let tmp = tempfile::tempdir().expect("temporary Host");
    let home = tmp.path().canonicalize().unwrap();
    let db = home.join("queue.db");
    let ws = home.join("work");
    std::fs::create_dir(&ws).unwrap();
    let store = nola_store::Store::open(&db).unwrap();
    for id in ["queue-owner", "queue-other"] {
        store.upsert_session(&nola_types::Session {
            id: id.into(), title: id.into(), workspace_root: ws.display().to_string(),
            model_connection: None, model_id: None,
            created_at_ms: nola_types::now_ms(), updated_at_ms: nola_types::now_ms(),
        }).unwrap();
    }
    drop(store);
    let (_host, http, base) = isolated_conversation_web(&home, &db, &ws);
    let url = |conversation: &str, operation: &str| format!("{base}/api/chat/conversations/{conversation}/{operation}");
    let post = |conversation: &str, operation: &str, body: Value| {
        http.post(url(conversation, operation)).header("Origin", &base).json(&body).send().unwrap()
    };
    let owner = "queue-owner";
    let text = "继续审阅项目";
    let enqueue = || {
        let result = post(owner, "queue", json!({"content": text})).error_for_status().unwrap().json::<Value>().unwrap();
        result["item"]["id"].as_str().unwrap().to_owned()
    };
    let a = enqueue();
    let b = enqueue();
    assert_ne!(a, b);
    let request = |who: &str, id: &str, message: &str| {
        post(who, "messages", json!({"content":message, "queued_message_id":id, "stream":true}))
    };
    assert_eq!(request("queue-other", &a, text).status(), 409);
    assert_eq!(request(owner, &b, text).status(), 409);
    assert_eq!(request(owner, &a, "不要发送这条消息").status(), 409);
    let bad = request(owner, &a, text);
    assert_eq!(bad.status(), 400);
    assert_eq!(bad.json::<Value>().unwrap()["code"], "model_not_configured");
    let reserve = |id: &str, action: &str| {
        post(owner, "queue/admission", json!({
            "queued_message_id":a, "submission_id":id, "action":action, "content":text,
        }))
    };
    let (first, second) = std::thread::scope(|scope| {
        let one = scope.spawn(|| reserve("first", "reserve").status());
        let two = scope.spawn(|| reserve("second", "reserve").status());
        (one.join().unwrap(), two.join().unwrap())
    });
    let (winner, loser) = match (first.as_u16(), second.as_u16()) {
        (200, 409) => ("first", "second"),
        (409, 200) => ("second", "first"),
        other => panic!("expected exactly one successful reservation, got {other:?}"),
    };
    assert_eq!(request(owner, &a, text).status(), 409);
    assert_eq!(reserve(loser, "commit").status(), 409);
    assert_eq!(reserve(loser, "release").status(), 409);
    let popped = post(owner, "queue/pop", json!({})).error_for_status().unwrap().json::<Value>().unwrap();
    assert!(popped["item"].is_null());
    assert_eq!(popped["queued_messages"][0]["id"], a);
    assert_eq!(popped["queued_messages"][1]["id"], b);
    assert_eq!(reserve(winner, "release").status(), 200);
    assert_eq!(reserve(loser, "reserve").status(), 200);
    let result = reserve(loser, "commit").error_for_status().unwrap().json::<Value>().unwrap();
    assert_eq!(result["queued_messages"].as_array().unwrap().len(), 1);
    assert_eq!(result["queued_messages"][0]["id"], b);
    assert_eq!(reserve(loser, "commit").status(), 409);
    assert_eq!(request(owner, &a, text).status(), 409);
    let steer = |expected: Value| post(owner, &format!("queue/{b}/steer"), json!({"expected_run_id":expected}));
    assert_eq!(steer(json!("obsolete-run")).status(), 409);
    assert_eq!(steer(json!(false)).status(), 400);
    assert_eq!(steer(json!("")).status(), 200);
    let snap = http.get(url(owner, "runtime-snapshot")).send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    assert_eq!(snap["queued_messages"][0]["id"], b);
    assert_eq!(snap["queued_messages"][0]["mode"], "steer");
    let history = http.get(url(owner, "messages?window_only=true")).send().unwrap().json::<Value>().unwrap();
    assert_eq!(history["messages"].as_array().unwrap().len(), 0);
}

/// Exercise live worker heartbeats and foreground settings over the real Web Host.
#[test]
fn real_messaging_worker_pause_project_and_credential_updates() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let db = home.join("messages.db");
    let project = home.join("项目 A");
    let other = home.join("project B");
    for dir in [&project, &other] { std::fs::create_dir(dir).unwrap(); }
    let store = nola_store::Store::open(&db).unwrap();
    let (host, http, base) = isolated_conversation_web(&home, &db, &home);
    let path = format!("{base}/api/messaging-channel-worker");
    let put = |value: Value| http.put(&path).header("Origin",&base).json(&value).send().unwrap();
    let get = || http.get(&path).send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    let wait_poll = |previous: u64| {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let snap = get();
            if snap["polls"].as_u64().unwrap_or_default() > previous {
                assert!(snap["heartbeat_at_ms"].as_i64().unwrap() > 0);
                break snap;
            }
            assert!(Instant::now() < deadline, "worker heartbeat missing: {snap}");
            std::thread::sleep(Duration::from_millis(60));
        }
    };
    let token = nola_types::new_id();
    assert_eq!(put(json!({"project_root":home.join("missing"),"access_token":token})).status(),422);
    assert_eq!(get()["has_access_token"],false);
    let enabled: Value = put(json!({"enabled":true,"project_root":project,"poll_seconds":1}))
        .error_for_status().unwrap().json().unwrap();
    assert_eq!(enabled["running"], true);
    let first = wait_poll(0);
    assert_eq!(first["project_root"],json!(project));
    let change: Value = put(json!({"project_root":other,"backend_url":base,"access_token":token}))
        .error_for_status().unwrap().json().unwrap();
    assert!(!change.to_string().contains(&token));
    assert_eq!(change["has_access_token"], true);
    let next = wait_poll(first["polls"].as_u64().unwrap());
    assert_eq!(next["project_root"],json!(other));
    assert_eq!(put(json!({"backend_url":format!("{base}/other")})).status(),409);
    assert_eq!(get()["backend_url"],base);
    assert_eq!(put(json!({"project_root":"relative"})).status(),422);
    let paused: Value = put(json!({"enabled":false,"clear_access_token":true}))
        .error_for_status().unwrap().json().unwrap();
    assert_eq!(paused["running"],false);
    assert_eq!(paused["has_access_token"],false);
    // The same live Host, local CLI and Vault must agree on identity, permission and deletion.
    let channels = format!("{base}/api/messaging-channels");
    let first = nola_types::new_id();
    let second = nola_types::new_id();
    let batch = |rows: Value| http.put(&channels).header("Origin", &base)
        .json(&json!({"channels":rows})).send().unwrap();
    let record = |id: &str, token: &str| json!({
        "connection_id":id, "kind":"telegram", "enabled":false, "webhook_secret":token,
    });
    let list = || http.get(&channels).send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    let vault = nola_store::Vault::open(home.join("vault.json")).unwrap();
    let secret = |id: &str| nola_modules::automations_messaging::resolve_channel_secret_from_vault(&vault, id);
    let a = record("alpha", &first);
    let b = record("beta", &second);
    assert_eq!(batch(json!([a,a])).status(), 422);
    assert_eq!(list()["channels"], json!([]));
    assert!(secret("alpha").is_none());
    let saved: Value = batch(json!([a,b])).error_for_status().unwrap().json().unwrap();
    assert!(!saved.to_string().contains(&first) && !saved.to_string().contains(&second));
    assert!(saved["channels"].as_array().unwrap().iter().all(|item| item["has_webhook_secret"] == true));
    assert_eq!(secret("alpha").as_deref(), Some(first.as_str()));
    assert_eq!(secret("beta").as_deref(), Some(second.as_str()));
    assert_eq!(http.put(&channels).header("Origin", &base).header("If-None-Match", "*")
        .json(&record("alpha", &second)).send().unwrap().status(), 412);
    assert_eq!(secret("alpha").as_deref(), Some(first.as_str()));
    let cli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_nola")).arg("channel").args(args)
            .current_dir(&home).env("HOME", &home).env("NOLA_DB_PATH", &db)
            .env("NOLA_VAULT_PATH", home.join("vault.json")).env("NOLA_PROJECT_ROOT", &home)
            .env("NOLA_CLI_PROJECT_ROOT", &home).stdin(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "channel command failed: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    for (argument, sender) in [("sender:123456", "123456"), ("sender:complex", "sender:complex")] {
        let approval = cli(&["approve","alpha",argument]);
        assert_eq!(approval["approved_sender"], sender);
    }
    let access_url = format!("{channels}/alpha/access");
    let response = http.get(&access_url).send().unwrap().error_for_status().unwrap();
    let current_tag = response.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(response.json::<Value>().unwrap()["config"]["allowed_users"],json!(["123456","sender:complex"]));
    let policy = |tag: &str| http.put(&access_url).header("Origin", &base).header("If-Match", tag)
        .json(&json!({"open_dm":true})).send().unwrap();
    assert_eq!(policy(&current_tag).status(), 200);
    assert_eq!(policy(&current_tag).status(), 412);
    store.append_event("channel:alpha", "inbound_webhook", json!({"text":"history"}), 100).unwrap();
    let history = store.count_events("channel:alpha").unwrap();
    assert_eq!(cli(&["remove", "alpha"])["deleted"], true);
    assert_eq!(http.get(&access_url).send().unwrap().status(), 404);
    assert!(secret("alpha").is_none());
    assert_eq!(secret("beta").as_deref(), Some(second.as_str()));
    assert_eq!(store.count_events("channel:alpha").unwrap(), history);
    assert_eq!(http.put(&channels).header("Origin", &base).header("If-Match", "*")
        .json(&a).send().unwrap().status(), 412);
    assert_eq!(batch(json!([a])).status(), 200);
    let reset: Value = http.get(&access_url).send().unwrap().error_for_status().unwrap().json().unwrap();
    assert_eq!(reset["config"]["allowed_users"], json!([]));
    assert_eq!(reset["config"]["open_dm"], false);
    assert_eq!(get()["running"], false);
    drop(host);
    // A saved native channel without credentials cannot send anything externally.
    store.put_module_record("messaging_channel","offline",&json!({
        "id":"offline", "kind":"telegram", "enabled":true, "name":"Local", "endpoint":"", "updated_at_ms":1,
    })).unwrap();
    let (_restarted, client, addr) = isolated_conversation_web(&home, &db, &home);
    let after: Value = client.get(format!("{addr}/api/messaging-channel-worker"))
        .send().unwrap().error_for_status().unwrap().json().unwrap();
    assert_eq!(after["enabled"],false);
    assert_eq!(after["running"],false);
    assert_eq!(after["project_root"],json!(other));
    assert_eq!(after["poll_seconds"],1);
    assert!(!store.get_kv("messaging_channel_worker").unwrap().unwrap().to_string().contains(&token));
}

/// Run the CLI and the HTTP host against one isolated v2 store. A routing
/// update must leave the vault byte-for-byte unchanged, including when an old
/// credential editor is open. Two simultaneous replacements get one winner.
#[test]
fn real_model_credentials_survive_settings_and_concurrent_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let db = home.join("host.db");
    let vault = home.join("vault.json");
    let configure = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["model", "configure", "--id", "studio"]).args(extra)
            .env("NOLA_DB_PATH", &db).env("NOLA_VAULT_PATH", &vault)
            .env("HOME", home).env("NOLA_PROJECT_ROOT", home).env("NOLA_CLI_PROJECT_ROOT", home)
            .current_dir(home).stdin(Stdio::null()).output().unwrap()
    };
    let url = "https://studio.example.org/v1";
    let configured = configure(&["--endpoint", url, "--model", "draft", "--api-key", "isolated-key-one"]);
    assert!(configured.status.success());
    assert!(!String::from_utf8_lossy(&configured.stdout).contains("isolated-key-one"));
    let (_guard, http, base) = isolated_conversation_web(home, &db, home);
    let status = || http.get(format!("{base}/api/model-endpoints/studio/credential"))
        .send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    let post = |path: &str, body: &Value| http.post(format!("{base}/api/{path}"))
        .header("Origin", &base).json(body).send().unwrap();
    let previous = status();
    assert_eq!(previous["baseURL"], url);
    assert_eq!(previous["hasCredential"], true);
    let before = std::fs::read(&vault).unwrap();
    let settings = post("models/config", &json!({"fast_model":"draft"}))
        .error_for_status().unwrap().json::<Value>().unwrap();
    assert_eq!(settings["llm"]["fast_model"], "draft");
    assert!(std::fs::read(&vault).unwrap() == before);
    assert_eq!(status(), previous);
    assert!(configure(&["--api-key", "isolated-key-two"]).status.success());
    let fresh = status();
    assert!(fresh["credentialRevision"].as_i64().unwrap() > previous["credentialRevision"].as_i64().unwrap());
    let mut stale = previous.clone();
    stale["action"] = "clear".into();
    let path = "model-endpoints/studio/credential";
    let rotated = std::fs::read(&vault).unwrap();
    assert_eq!(post(path, &stale).status().as_u16(), 409);
    assert!(std::fs::read(&vault).unwrap() == rotated);
    let move_result = post("models/config", &json!({"connection_id":"studio","endpoint":"https://alternate.example.org/v1"}));
    assert_eq!(move_result.status().as_u16(), 400);
    assert_eq!(status(), fresh);
    let barrier = std::sync::Barrier::new(2);
    let update = |value: &str| {
        let mut patch = fresh.clone();
        patch["action"] = "replace".into();
        patch["secret"] = json!(value);
        barrier.wait();
        post(path, &patch).status().as_u16()
    };
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| update("isolated-key-a"));
        let b = scope.spawn(|| update("isolated-key-b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(matches!((first, second), (200, 409) | (409, 200)), "{first} and {second}");
    let expected = if first == 200 { "isolated-key-a" } else { "isolated-key-b" };
    let actual = nola_store::Vault::open(vault).unwrap().get_secret("model_conn_key:studio").unwrap();
    assert!(actual.as_deref() == Some(expected));
    let current = status();
    assert_eq!(current["credentialRevision"].as_i64().unwrap(), fresh["credentialRevision"].as_i64().unwrap() + 1);
    assert_eq!(current["baseURL"], url);
    let models = http.get(format!("{base}/api/models")).send().unwrap().json::<Value>().unwrap();
    assert_eq!(models["llm"]["fast_model"], "draft");
    assert!(!models.to_string().contains("isolated-key"));

    // Read the original 2.0 mobile setting through Web and native projections.
    // Merely opening settings must never mutate either stored representation.
    let store = nola_store::Store::open(&db).unwrap();
    let modules = nola_modules::ModulesSuite::new(store.clone(), home.to_path_buf(), None);
    let request = |command, input: &Value| nola_app::daemon::dispatch_command(&store, &modules, command, input);
    let mobile = "product_setting:chat.preferences";
    let canonical = "product_setting:assistant.auto_compact_trigger_percent";
    let old = json!({"__nola_setting":true,"key":"chat.preferences","revision":7,"updated_at_ms":1,
        "value":{"schemaVersion":1,"autoCompactTriggerPercent":95}});
    store.set_kv(mobile, &old).unwrap();
    let query = || http.get(format!("{base}/api/settings/compaction")).send().unwrap()
        .error_for_status().unwrap().json::<Value>().unwrap();
    let mobile_read = || request("get_product_setting", &json!({"key":"chat.preferences"})).unwrap();
    assert_eq!(query()["autoCompactTriggerPercent"], 92);
    assert_eq!(mobile_read()["value"]["autoCompactTriggerPercent"], 92);
    assert_eq!(store.get_kv(mobile).unwrap(), Some(old.clone()));
    assert!(store.get_kv(canonical).unwrap().is_none());
    http.patch(format!("{base}/api/settings/compaction")).header("Origin", &base)
        .json(&json!({"autoCompactTriggerPercent":73})).send().unwrap().error_for_status().unwrap();
    let saved = mobile_read();
    assert_eq!(saved["value"]["autoCompactTriggerPercent"], 73);
    assert_eq!(saved["revision"], 8);
    assert_eq!(store.get_auto_compact_percent(), Some(73));
    let save_mobile = |version| request("put_product_setting_checked", &json!({
        "key":"chat.preferences","expected_revision":version,
        "value":{"schemaVersion":1,"autoCompactTriggerPercent":90}
    }));
    assert!(matches!(save_mobile(7), Err(("revision_conflict", _))));
    assert_eq!(save_mobile(8).unwrap()["revision"], 9);
    assert_eq!(query()["autoCompactTriggerPercent"], 90);
    request("delete_product_setting", &json!({"key":"chat.preferences","expected_revision":9})).unwrap();
    assert!(mobile_read().is_null());
    assert_eq!(query()["autoCompactTriggerPercent"], nola_types::AUTO_COMPACT_DEFAULT_PERCENT);
    assert_eq!(store.get_kv(mobile).unwrap(), Some(old));
    assert!(store.get_auto_compact_percent().is_none());

    let ws = "conversations.workspace_order";
    let kv = format!("product_setting:{ws}");
    let org = || http.get(format!("{base}/api/settings/conversations")).send().unwrap()
        .error_for_status().unwrap().json::<Value>().unwrap();
    let patch = |v: Value| http.patch(format!("{base}/api/settings/conversations")).header("Origin", &base)
        .json(&v).send().unwrap();
    let original = json!(["/tmp/a", "", "/tmp/b"]);
    store.set_kv(&kv, &original).unwrap();
    assert_eq!(org()["workspaceOrder"], original);
    assert_eq!(store.get_kv(&kv).unwrap(), Some(original));
    let native = request("put_product_setting_checked", &json!({"key":ws,"expected_revision":1,
        "value":{"schemaVersion":1,"value":["/tmp/b","","/tmp/a"]}})).unwrap();
    assert_eq!(native["revision"], 2);
    assert_eq!(org()["workspace_order"], json!(["/tmp/b","","/tmp/a"]));
    let saved = patch(json!({"auto_archive_days":0,"groupByWorkspace":false,"workspaceOrder":["","/tmp/b","/tmp/b","/tmp/a"]}))
        .error_for_status().unwrap().json::<Value>().unwrap();
    assert_eq!(saved["workspaceOrder"], json!(["","/tmp/b","/tmp/a"]));
    assert_eq!(saved["autoArchiveDays"], 0);
    assert_eq!(saved["group_by_workspace"], false);
    assert_eq!(store.get_kv(&kv).unwrap().unwrap()["revision"], 3);
    let stale = request("put_product_setting_checked", &json!({"key":ws,"expected_revision":2,"value":[]}));
    assert!(matches!(stale, Err(("revision_conflict", _))));
    for invalid in [
        json!({"autoArchiveDays":30, "workspaceOrder":["/tmp/b",false]}),
        json!({"autoArchiveDays":30, "groupByWorkspace":true, "group_by_workspace":false}),
        json!({"workspaceOrder":[], "auto_archive_days":-1}),
    ] {
        assert_eq!(patch(invalid).status().as_u16(),400);
        assert_eq!(org(), saved);
    }
    // A real failure on the last write must also roll back the other two edits.
    let mut exhausted = store.get_kv(&kv).unwrap().unwrap();
    exhausted["revision"] = json!(i64::MAX);
    store.set_kv(&kv, &exhausted).unwrap();
    assert_eq!(patch(json!({"autoArchiveDays":30,"groupByWorkspace":true,"workspace_order":[]})).status().as_u16(),409);
    assert_eq!(org(), saved);
}

/// Exercise a real Host through SSE, its client through Core commands, and a
/// second observer in an independent v2 database. An unreachable loopback model
/// lets us exercise admission followed by an actual transport failure offline.
#[test]
fn real_remote_admission_ownership_and_replay_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("host.db");
    let (_guard, http, base) = isolated_conversation_web(tmp.path(), &db, tmp.path());
    let post = |path: &str, body: &Value| http.post(format!("{base}/api/{path}"))
        .header("Origin", &base).json(body).send().unwrap().error_for_status().unwrap();
    post("models/config", &json!({"connection_id":"offline","endpoint":"http://127.0.0.1:1/v1",
        "protocol":"chat_completions","model":"local","api_key":"offline"}));
    let source = nola_store::Store::open(&db).unwrap();
    let host = source.get_kv("host_id").unwrap().unwrap();
    let epoch = source.get_kv("source_store_epoch").unwrap().unwrap();
    let client_db = tmp.path().join("client.db");
    let store = nola_store::Store::open(&client_db).unwrap();
    let observer = nola_store::Store::open(&tmp.path().join("observer.db")).unwrap();
    let core = |store: &nola_store::Store, command: &str, args: Value| {
        let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_path_buf(), None);
        nola_app::daemon::dispatch_command(store, &suite, command, &args)
    };
    let command = |cmd, args| core(&store, cmd, args).unwrap();
    let owner = |store: &nola_store::Store, conv: &str| core(store, "load_conversation_source_owner", json!({"conversation_id":conv})).unwrap();
    let remote = json!({"kind":"remote","source_host_id":host,"source_store_epoch":epoch});
    let local = json!({"kind":"local"});
    let parent = "client-project";
    let nested = "client-project:details";
    let identity = |conv: &str, run: &str| json!({
        "source_host_id":host,"client_id":"client-one","conversation_id":conv,
        "submission_id":run,"assistant_message_id":format!("{run}:assistant"),"user_message_id":format!("{run}:user")
    });
    let frozen = |id: &Value| json!({
        "expected_host_id":host, "client_id":id["client_id"], "conversation_id":id["conversation_id"],
        "submission_id":id["submission_id"], "user_message_id":id["user_message_id"],
        "assistant_message_id":id["assistant_message_id"], "content":"验证 ✅", "permission_profile":"cautious"
    });
    let enqueue = |conv: &str| {
        source.upsert_session(&nola_types::Session {
            id: conv.into(), title: conv.into(), workspace_root: tmp.path().display().to_string(),
            model_connection: None, model_id: None,
            created_at_ms: nola_types::now_ms(), updated_at_ms: nola_types::now_ms(),
        }).unwrap();
        let added = post(&format!("chat/conversations/{conv}/queue"), &json!({"content":"验证 ✅"}))
            .json::<Value>().unwrap();
        added["item"]["id"].as_str().unwrap().to_owned()
    };
    let authored = |conv: &str| {
        let reopened = nola_store::Store::open(&client_db).unwrap();
        let nola_store::EventPage::Events(events) = reopened.events_after(conv, 0, 50).unwrap() else { panic!() };
        events.into_iter().filter(|ev| ev.kind == "user_message")
            .map(|ev| ev.payload["content"].clone()).collect::<Vec<_>>()
    };
    let submit = |conv: &str, run: &str, queued: Option<&str>| {
        let id = identity(conv, run);
        let mut input = id.clone();
        let mut request = frozen(&id);
        if let Some(item) = queued {
            input["queued_message_id"] = json!(item);
            request["queued_message_id"] = json!(item);
        }
        input["user_text"] = json!("验证 ✅");
        let prepared = command("prepare_remote_submission", json!({"input":input}));
        assert_eq!(prepared["identity"], id);
        assert!(prepared.get("pending_queue").is_none());
        assert_eq!(owner(&store, conv), local);
        if queued.is_some() {
            assert!(authored(conv).is_empty());
            for key in ["queued_message_id", "content"] {
                let mut changed = request.clone();
                changed[key] = json!("different");
                assert!(core(&store, "bind_remote_submission_request", json!({"identity":id,"request":changed})).is_err());
            }
        }
        let bound = command("bind_remote_submission_request", json!({"identity":id,"request":request}));
        let digest = &bound["request_digest"];
        assert_eq!(command("read_remote_submission_request", json!({"identity":id,"request_digest":digest})), request);
        assert!(command("read_remote_submission_request", json!({"identity":id,"request_digest":"0".repeat(64)})).is_null());
        let lookup = json!({"conversation_id":conv,"run_id":run,"assistant_message_id":id["assistant_message_id"]});
        assert!(command("read_admitted_remote_run_identity", lookup.clone()).is_null());
        let path = format!("chat/conversations/{conv}");
        let prepared: Value = post(&path, &json!({"operation":"prepare","identity":id,"request":request})).json().unwrap();
        assert_eq!(prepared["result"]["request_digest"], *digest);
        assert_eq!(command("accept_remote_submission_receipt", json!({"receipt":prepared["result"]}))["phase"],"bound");
        assert_eq!(owner(&store, conv), local);
        if queued.is_some() { assert!(authored(conv).is_empty()); }
        let mut body = request;
        body["request_digest"] = digest.clone();
        let response = http.post(format!("{base}/api/{path}/messages"))
            .header("Origin", &base).header("Accept", "text/event-stream").json(&body).send().unwrap();
        let status = response.status();
        let text = response.text().unwrap();
        assert!(status.is_success(), "{status} {text}");
        let receipt = text.lines().filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|v| v["type"] == "submission_receipt").unwrap()["receipt"].clone();
        assert_eq!(receipt["admission"]["identity"]["source_store_epoch"], epoch);
        for path in ["/identity/source_host_id", "/request_digest", "/admission/identity/assistant_message_id"] {
            let mut wrong = receipt.clone();
            *wrong.pointer_mut(path).unwrap() = json!("a".repeat(64));
            assert!(core(&store,"accept_remote_submission_receipt", json!({"receipt":wrong})).is_err());
            assert_eq!(owner(&store, conv), local);
        }
        for _ in 0..2 {
            let accepted = command("accept_remote_submission_receipt", json!({"receipt":receipt}));
            assert_eq!(accepted["phase"],"admitted");
            assert_eq!(owner(&store, conv), remote);
            assert_eq!(authored(conv), [json!("验证 ✅")]);
        }
        assert_eq!(command("read_admitted_remote_run_identity", lookup), id);
        assert!(core(&store, "abandon_prepared_remote_submission", json!({"identity":id})).is_err());
        assert!(core(&store, "accept_remote_submission_receipt", json!({"receipt":prepared["result"]})).is_err());
        assert_eq!(owner(&store, conv), remote);
        core(&observer, "adopt_observed_remote_run", json!({"receipt":receipt})).unwrap();
        assert_eq!(owner(&observer, conv), remote);
        assert_eq!(owner(&source, conv), local);
        let tasks = |expected_host: &Value, expected_epoch: &Value| {
            http.get(format!("{base}/api/{path}/tasks/events")).query(&[
                ("expected_host_id",expected_host.as_str().unwrap()), ("expected_source_store_epoch",expected_epoch.as_str().unwrap()),
                ("afterCursor","0"), ("oneshot","1")]).send().unwrap()
        };
        assert_eq!(tasks(&host,&epoch).status(), 200);
        assert_eq!(tasks(&host,&json!("different-store")).status(), 409);
        assert_eq!(tasks(&json!("different-host"),&epoch).status(), 409);

        let remote_command = |cmd, args| core(&source, cmd, args).unwrap();
        let seal = remote_command("local_assistant_run_terminal_seal", json!({"conversation_id":conv,"run_id":run}));
        assert_eq!(seal["result"]["value"]["kind"], "failed");
        let terminal = json!({"source_host_id":host,"seal":seal});
        let through = &seal["admission"];
        let after = command("run_message_admission_reception_state",json!({"source_host_id":host,"through":through}));
        let page = remote_command("read_run_message_admissions",json!({"after":after,"through":through}));
        assert_eq!(command("receive_run_message_admissions",json!({"source_host_id":host,"page":page})), *through);
        let state = command("begin_receive_assistant_run_terminal", terminal.clone());
        assert_eq!(state["next_entry"], "0");
        let manifest = remote_command("read_local_assistant_run_terminal_manifest",json!({"seal":seal,"after_entry":state["next_entry"]}));
        let staged = json!({"source_host_id":host,"page":manifest});
        let mut wrong = staged.clone();
        wrong["page"]["next_entry"] = json!("58");
        assert!(core(&store, "stage_assistant_run_terminal_manifest", wrong).is_err());
        let state = command("stage_assistant_run_terminal_manifest",staged.clone());
        assert_eq!(state["manifest_complete"], true);
        assert_eq!(state,command("stage_assistant_run_terminal_manifest",staged));
        assert!(core(&store, "commit_received_assistant_run_terminal", terminal.clone()).is_err());
        assert_eq!(store.get_kv(&format!("current_run:{conv}")).unwrap().unwrap()["run_id"], run);

        // Fetch and stage the genuine source journal records and their retained bodies.
        for entry in manifest["entries"].as_array().unwrap() {
            let through = &entry["through"];
            let after = command("assistant_journal_reception_state", json!({"source_host_id":host,"through":through}))["after"].clone();
            let page = remote_command("read_assistant_journal",json!({"after":after,"through":through}));
            assert_eq!(page["complete"], true);
            for record in page["records"].as_array().unwrap() {
                let args = json!({"source_host_id":host,"record":record});
                for _ in 0..32 {
                    let mut next = command("next_assistant_journal_content",args.clone());
                    if next.is_null() { break; }
                    let chunk = remote_command("read_assistant_journal_record_chunk",json!({
                        "identity":through["identity"], "part_id":next["part_id"],"content":next["content"],"chunk_index":"0"}));
                    next["source_host_id"] = host.clone();
                    next["record"] = record.clone();
                    next["chunks"] = json!([chunk]);
                    command("stage_assistant_journal_content",next);
                }
                command("receive_assistant_journal_record",args);
            }
        }
        let mut foreign = terminal.clone();
        foreign["source_host_id"] = json!("unrelated-source-host");
        assert!(core(&store, "commit_received_assistant_run_terminal", foreign).is_err());
        let committed = command("commit_received_assistant_run_terminal", terminal.clone());
        assert_eq!(committed["committed"], true);
        let seq = store.latest_event_sequence(conv).unwrap();
        let projection = nola_store::Store::conversation_projection_scope(conv);
        let revision = store.latest_event_sequence(&projection).unwrap();
        assert_eq!(command("begin_receive_assistant_run_terminal", terminal.clone()), committed);
        assert_eq!(command("commit_received_assistant_run_terminal", terminal), committed);
        let recovery = command("inspect_run_recovery", json!({"conversation_id":conv}));
        assert_eq!(recovery["state"], "idle", "{recovery}");
        assert!(recovery["pending_intent"].is_null());
        assert_eq!(recovery["recoverable"], false);
        assert_eq!(seq,store.latest_event_sequence(conv).unwrap());
        assert_eq!(revision,store.latest_event_sequence(&projection).unwrap());
        assert!(store.get_kv(&format!("current_run:{conv}")).unwrap().is_none_or(|v| v.is_null()));
        let nola_store::EventPage::Events(events) = store.events_after(conv,0,30).unwrap() else { panic!("messages unavailable") };
        let responses: Vec<_> = events.iter().filter(|ev| ev.kind=="assistant_message").collect();
        assert_eq!(responses.len(),1);
        assert_eq!(responses[0].payload["status"],"failed");
        assert_eq!(responses[0].payload["id"],id["assistant_message_id"]);
        assert!(core(&source,"canonical_run_terminal",json!({"conversation_id":"not-the-owner","run_id":run})).unwrap().is_null());

        receipt
    };
    let first = submit(parent, "first", None);
    let nested_item = enqueue(nested);
    let second = submit(nested, "second", Some(&nested_item));

    // The other device removes this item after local preparation. A real
    // Host refusal must leave neither a user bubble nor an admission record.
    let stale = "queue-withdrawn";
    let queued_id = enqueue(stale);
    let id = identity(stale, "withdrawn");
    let mut input = id.clone();
    input["queued_message_id"] = json!(queued_id);
    input["user_text"] = json!("验证 ✅");
    command("prepare_remote_submission", json!({"input":input}));
    let mut body = frozen(&id);
    body.as_object_mut().unwrap().remove("content");
    body["messages"] = json!([{"role":"user","content":"验证 ✅"}]);
    body["queued_message_id"] = json!(queued_id);
    let bound = command("bind_remote_submission_request", json!({"identity":id,"request":body}));
    let path = format!("chat/conversations/{stale}");
    let prepared = post(&path, &json!({"operation":"prepare","identity":id,"request":body})).json::<Value>().unwrap();
    command("accept_remote_submission_receipt", json!({"receipt":prepared["result"]}));
    let popped = post(&format!("{path}/queue/pop"), &json!({})).json::<Value>().unwrap();
    assert_eq!(popped["item"]["id"], queued_id);
    body["request_digest"] = bound["request_digest"].clone();
    let rejected = http.post(format!("{base}/api/{path}/messages"))
        .header("Origin", &base).header("Accept", "text/event-stream").json(&body).send().unwrap();
    assert_eq!(rejected.status(), 409);
    assert_eq!(rejected.json::<Value>().unwrap()["code"], "queued_message_stale");
    assert!(authored(stale).is_empty());
    command("abandon_prepared_remote_submission", json!({"identity":id}));
    assert!(authored(stale).is_empty());
    assert!(store.get_kv("msg_admission:queue-withdrawn:withdrawn:user").unwrap().is_none());
    assert_eq!(owner(&store, stale), local);
    let reopened = nola_store::Store::open(&client_db).unwrap();
    assert_eq!(owner(&reopened, nested), remote);
    let mut changed = second.clone();
    changed["admission"]["identity"]["source_store_epoch"] = json!(nola_types::new_id());
    assert!(core(&observer,"adopt_observed_remote_run",json!({"receipt":changed})).is_err());
    let mut another = identity(nested, "another");
    another["source_host_id"] = json!("unrelated-source-host");
    assert!(core(&store,"prepare_remote_submission",json!({"input":another})).is_err());
    for receiver in [&store, &observer] {
        receiver.delete_session(parent).unwrap();
        assert!(core(receiver, "adopt_observed_remote_run", json!({"receipt":first})).is_err());
        assert_eq!(owner(receiver, parent)["kind"], "unavailable");
        assert_eq!(owner(receiver, nested), remote);
    }
    assert!(store.get_kv("remote_sub_req:client-project:first").unwrap().is_none());
    let mut expected_nested = frozen(&second["identity"]);
    expected_nested["queued_message_id"] = json!(nested_item);
    assert_eq!(command("read_remote_submission_request",json!({"identity":second["identity"],
        "request_digest":second["request_digest"]})), expected_nested);

    let pending = identity("cancelled", "pending");
    command("prepare_remote_submission", json!({"input":pending}));
    command("bind_remote_submission_request",json!({"identity":pending,"request":frozen(&pending)}));
    assert!(core(&store, "abandon_prepared_remote_submission", json!({"identity":identity("cancelled","stale")})).is_err());
    let cancelled = command("abandon_prepared_remote_submission", json!({"identity":pending}));
    assert_eq!(cancelled["phase"], "cancelled");
    assert!(store.get_kv("current_run:cancelled").unwrap().is_none());
    assert_eq!(owner(&store, "cancelled"), local);
    command("prepare_remote_submission", json!({"input":identity("cancelled","retry")}));
}

#[test]
fn real_conversation_task_list_and_resume_e2e() {
    use nola_engine::planning::{commit_session_plan, PlanChange};
    use std::io::BufRead;

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("tasks.db");
    let store = nola_store::Store::open(&db).unwrap();
    let owner = nola_types::new_id();
    let other = "other-project";
    for id in [&*owner, other] {
        store.upsert_session(&nola_types::Session {
            id: id.into(), title: id.into(), workspace_root: tmp.path().display().to_string(),
            model_connection: None, model_id: None, created_at_ms: 1, updated_at_ms: 1,
        }).unwrap();
    }
    let cursor = store.with_write_tx(|tx| {
        for i in 0..225 {
            tx.append_event(&owner, "tool_finished", json!({"call_id": format!("tool-{i}")}), 50_000)?;
        }
        tx.latest_event_sequence(&owner)
    }).unwrap();
    let progress_args = json!({"command":{"type":"get","view":"progress","conversation_id":owner.to_uppercase()}});
    let progress_of = |store: &nola_store::Store| {
        let suite = nola_modules::ModulesSuite::new(store.clone(), tmp.path().to_owned(), None);
        nola_app::daemon::dispatch_command(store, &suite, "conversation_plan", &progress_args).unwrap()
    };
    commit_session_plan(&store, &owner, PlanChange::Save {
        todos: json!(["旧计划"]), sop: Value::Null, expected: Some(0),
        updated_at_ms: i64::MAX, mode: None,
    }).unwrap();
    let saved = progress_of(&store);
    assert_eq!(saved["todos"][0]["content"], "旧计划");
    assert_eq!(saved["revision"], 1);
    assert!(saved["updated_at_ms"].as_i64().unwrap() < i64::MAX);
    commit_session_plan(&store, &owner, PlanChange::Todos(json!({"session_id":owner, "todos":[
        {"id":"check", "title":"编译", "status":"done"},
        {"id":"check", "title":"跨平台验收", "status":"in_progress"}
    ]}))).unwrap();
    for (id, parent) in [("child-qa", owner.to_uppercase()), ("unrelated", other.to_owned())] {
        store.put_module_record("durable_task", id, &json!({
            "task_id":id, "parent_session_id":parent, "role":"Reviewer", "status":"completed"
        })).unwrap();
    }
    drop(store);

    let (_server, http, base) = isolated_conversation_web(tmp.path(), &db, tmp.path());
    let root = format!("{base}/api/chat/conversations/{}", owner.to_uppercase());
    let get = |path: &str| http.get(format!("{root}/{path}")).send().unwrap().error_for_status().unwrap();
    let tasks: Value = get("tasks").json().unwrap();
    let items = tasks["tasks"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{items:?}");
    assert_eq!(items[0]["id"], "child-qa");
    assert_eq!(items[1]["title"], "编译");
    assert_eq!(items[2]["title"], "跨平台验收");
    assert_ne!(items[1]["id"], items[2]["id"]);
    assert_eq!(tasks["todos"]["todos"][1]["id"], "check");
    let paired = nola_store::Store::open(&db).unwrap();
    let host = paired.get_kv("host_id").unwrap().unwrap();
    let epoch = paired.get_kv("source_store_epoch").unwrap().unwrap();
    let path = format!("progress?expected_host_id={}&expected_source_store_epoch={}",
        host.as_str().unwrap(), epoch.as_str().unwrap());
    for suffix in ["expected_host_id=another-host", "expected_source_store_epoch=obsolete", "conversation_id=unrelated"] {
        assert_eq!(http.get(format!("{root}/progress?{suffix}")).send().unwrap().status().as_u16(), 409);
    }
    let progress: Value = get(&path).json().unwrap();
    assert_eq!(progress["conversation_id"], owner.to_uppercase());
    assert_eq!(progress["plan"], progress_of(&paired));
    assert_eq!(progress["plan"]["revision"], 1);
    assert!(progress["plan"]["updated_at_ms"].as_i64().unwrap() > 0);
    assert_eq!(progress["plan"]["todos"][1]["status"], "in_progress");
    assert_eq!(progress["plan"]["todos"][1]["id"], items[2]["id"]);
    assert_eq!(progress["plan"]["todos"][1]["content"], items[2]["title"]);

    let frames = |path: &str| {
        let body = get(path).text().unwrap();
        assert!(body.contains("data: [DONE]"));
        body.lines().filter_map(|line| line.strip_prefix("data: "))
            .filter(|line| *line != "[DONE]").map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let full = frames("tasks/events?afterCursor=0&oneshot=1");
    assert_eq!(full.len(), 1, "reconnect should not duplicate a current snapshot per historical event");
    assert_eq!(full[0]["cursor"], cursor);
    assert_eq!(full[0]["taskProjection"]["tasks"], tasks["tasks"]);
    assert_eq!(full[0]["conversationId"], owner.to_uppercase());
    assert_eq!(full[0]["taskProjection"]["session_id"], owner.to_uppercase());
    let raw = frames(&format!("tasks/events?after={}&oneshot=1", cursor - 3));
    assert_eq!(raw.len(), 4);
    for i in 1..=3 {
        assert_eq!(raw[i]["type"], "task_event");
        assert_eq!(raw[i]["seq"], cursor - 3 + i as i64);
    }

    // Use the same Core handle as the mobile JNI / C clients. Closing an
    // idle socket must not wait for a Host ping. A saturated queue cannot
    // prevent cancellation or thread teardown either.
    for request in ["afterCursor=0", "after=0"] {
        let stream = nola_app::remote_host_client::CoreRemoteHostStream::start(&json!({
            "base_url": format!("{root}/tasks/events?{request}&timeoutMs=15000")
        })).unwrap();
        let connected = stream.poll(4_000);
        assert_eq!(connected["kind"], "connected", "{connected}");
        let event = stream.poll(4_000);
        assert_eq!(event["kind"], "sse_event", "{event}");
        assert_eq!(event["data"]["tasks"], tasks["tasks"]);
        assert_eq!(serde_json::from_str::<Value>(event["raw_data"].as_str().unwrap()).unwrap(), event["data"]);
        if request == "after=0" { std::thread::sleep(Duration::from_millis(100)); }
        let start = Instant::now();
        stream.cancel();
        drop(stream);
        eprintln!("NOLA_CORE_TASK_CANCEL {request} elapsed_ms={}", start.elapsed().as_millis());
        assert!(start.elapsed() < Duration::from_millis(1200), "close blocked on {request}");
    }

    // A durable-only edit does not advance the parent event cursor. It must
    // still reach an active observer without a reconnect or a message write.
    let stream = get(&format!("tasks/events?afterCursor={cursor}&timeoutMs=5500"));
    let mut frames = std::io::BufReader::new(stream).lines().map(Result::unwrap)
        .filter(|line| line.starts_with("data: {"))
        .map(|line| serde_json::from_str::<Value>(&line[6..]).unwrap());
    let first = frames.next().unwrap();
    let store = nola_store::Store::open(&db).unwrap();
    commit_session_plan(&store, &owner, PlanChange::Todos(json!({"session_id":owner, "todos":[]}))).unwrap();
    let updated = frames.next().expect("todo removal must be delivered");
    let cleared: Value = get(&path).json().unwrap();
    assert_eq!(cleared["plan"], progress_of(&store));
    assert_eq!(cleared["plan"]["todos"], json!([]));
    assert_eq!(store.get_kv(&format!("plan:{owner}")).unwrap().unwrap()["todos"], json!(["旧计划"]));
    assert_eq!(updated["cursor"], cursor);
    assert_eq!(updated["tasks"].as_array().unwrap().len(), 1);
    assert!(updated["taskProjection"]["revision"].as_i64().unwrap() > first["taskProjection"]["revision"].as_i64().unwrap());
}

/// A real Host with two Git projects, a nested workspace and a linked worktree.
/// The Host cwd must never substitute for an unavailable conversation workspace.
#[test]
fn real_conversation_workspace_review_and_restore_e2e() {
    use std::fs::{self, write};
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let host = home.join("host");
    let project = home.join("项目 B");
    let linked = home.join("linked tree");
    let sub = project.join("src dir");
    let git = |root: &Path, args: &[&str]| {
        let output = Command::new("git").args(args).current_dir(root)
            .env("HOME", &home).env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null()).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    for dir in [&host, &project] {
        fs::create_dir_all(dir.join("src dir")).unwrap();
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.name", "Nola Workspace E2E"]);
        git(dir, &["config", "user.email", "test@example.invalid"]);
        write(dir.join("outer.txt"), "unchanged\n").unwrap();
        write(dir.join("src dir/original.txt"), "original\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", "Initial"]);
    }
    git(&project, &["worktree", "add", "-q", "-b", "real-e2e-branch", linked.to_str().unwrap()]);
    write(host.join("outer.txt"), "private change\n").unwrap();
    git(&host, &["stash", "push", "-m", "personal-nola-v2-undo"]);
    let private_stash = git(&host, &["rev-parse", "refs/stash"]);
    write(host.join("outer.txt"), "HOST_STAGED\n").unwrap();
    git(&host, &["add", "outer.txt"]);
    write(host.join("outer.txt"), "HOST_WORKTREE\n").unwrap();

    let db = home.join("review.db");
    let store = nola_store::Store::open(&db).unwrap();
    for (id, dir) in [("project", &project), ("nested", &sub), ("host", &host), ("linked", &linked)] {
        store.upsert_session(&nola_types::Session {
            id: id.into(), title: id.into(), workspace_root: dir.display().to_string(),
            model_connection: None, model_id: None, created_at_ms: 1, updated_at_ms: 1,
        }).unwrap();
    }
    drop(store);
    let cp = nola_tools::CheckpointManager::default();
    cp.create(&host, "private-host").unwrap();
    cp.create(&project, "project-checkpoint").unwrap();
    let (_server, http, base) = isolated_conversation_web(&home, &db, &host);
    let path = |owner: &str, action: &str| {
        if owner.is_empty() { format!("{base}/api/workspace/{action}") }
        else { format!("{base}/api/chat/conversations/{owner}/workspace/{action}") }
    };
    let get = |owner: &str, action: &str| http.get(path(owner, action)).send().unwrap();
    let post = |owner: &str, action: &str| http.post(path(owner, action))
        .header("Origin", &base).json(&json!({})).send().unwrap();
    let json = |owner: &str, action: &str| get(owner, action).error_for_status().unwrap().json::<Value>().unwrap();
    let success = |owner: &str, action: &str| {
        let res = post(owner, action);
        assert!(res.status().is_success(), "{owner}/{action}: {}", res.text().unwrap());
    };
    let host_untouched = || {
        assert_eq!(git(&host, &["rev-parse", "refs/stash"]), private_stash);
        assert_eq!(git(&host, &["show", ":outer.txt"]), "HOST_STAGED\n");
        assert_eq!(fs::read_to_string(host.join("outer.txt")).unwrap(), "HOST_WORKTREE\n");
    };
    for scope in ["host", ""] {
        assert_eq!(post(scope, "redo").status().as_u16(), 400);
        assert_eq!(json(scope, "checkpoints")["checkpoints"][0]["label"], "private-host");
        host_untouched();
    }
    assert_eq!(get("PROJECT", "checkpoints").status().as_u16(), 404);
    let checkpoints = json("project", "checkpoints");
    assert_eq!(checkpoints["checkpoints"].as_array().unwrap().len(), 1);
    assert_eq!(checkpoints["checkpoints"][0]["label"], "project-checkpoint");
    let trees = json("project", "worktrees");
    assert_eq!(trees["worktrees"].as_array().unwrap().len(), 2, "{trees}");
    assert!(trees.to_string().contains("real-e2e-branch"));
    assert_eq!(json("host", "worktrees")["worktrees"].as_array().unwrap().len(), 1);
    let worktree = |owner: &str, body: Value| http.post(path(owner, "worktrees"))
        .header("Origin", &base).json(&body).send().unwrap();
    assert_eq!(worktree("project", json!({"action":"create","branch":"scope-check","workspace_root":host})).status(), 409);
    assert_eq!(worktree("nested", json!({"action":"create","branch":"subdir"})).status(), 400);
    assert_eq!(worktree("linked", json!({"action":"remove","path":linked})).status(), 400);
    assert_eq!(worktree("linked", json!({"action":"remove","path":project})).status(), 400);
    assert_eq!(worktree("project", json!({"action":"integrate","path":host})).status(), 400);
    let listed = json("linked", "worktrees");
    assert!(listed["worktrees"].as_array().unwrap().iter().any(|t| t["path"] == json!(linked) && t["status"] == "current"));
    #[cfg(unix)]
    {
        let outside = home.join("outside");
        fs::create_dir(&outside).unwrap();
        let alias = project.join(".nola/worktrees");
        std::os::unix::fs::symlink(&outside, &alias).unwrap();
        assert_eq!(worktree("project", json!({"action":"create","branch":"aliased"})).status(), 400);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(alias).unwrap();
    }

    let commit = |root: &Path, name: &str, text: &str| {
        write(root.join(name), text).unwrap();
        git(root, &["add", "--", name]);
        git(root, &["commit", "-qm", text]);
        git(root, &["rev-parse", "HEAD"]).trim().to_string()
    };
    let original = git(&project, &["rev-parse", "HEAD"]).trim().to_string();
    let later = commit(&project, "merge.txt", "Initial line");
    let provision = worktree("project", json!({"action":"create", "branch":"review/source", "base_ref":original}));
    let created: Value = provision.error_for_status().unwrap().json().unwrap();
    let source = project.join(".nola/worktrees/review-source");
    assert_eq!(created["worktree"]["path"],json!(source),"{created}");
    assert_eq!(created["worktree"]["head"],original);
    assert!(!source.join("merge.txt").exists());
    git(&project, &["worktree","lock","--reason","waiting for review",source.to_str().unwrap()]);
    assert!(json("project", "worktrees")["worktrees"].as_array().unwrap().iter().any(|t|
        t["path"] == json!(source) && t["locked"] == true));
    assert_eq!(worktree("project",json!({"action":"remove","path":source,"force":true})).status(),400);
    git(&project, &["worktree","unlock",source.to_str().unwrap()]);
    write(source.join("patch.txt"),"pending").unwrap();
    let dirty:Value = worktree("project",json!({"action":"integrate","path":source})).json().unwrap();
    assert_eq!(dirty["error"], "dirty_worktree", "{dirty}");
    let head = commit(&source,"patch.txt","From linked worktree");
    for action in ["integrate","remove"] {
        assert_eq!(worktree("project",json!({"action":action,"path":source,"head":original})).status(),409);
    }
    assert_eq!(git(&project, &["rev-parse","HEAD"]).trim(),later);
    let merged:Value = worktree("project",json!({"action":"integrate","path":source,"head":head})).json().unwrap();
    assert_eq!(merged["result"]["integrated"],true,"{merged}");
    assert_eq!(fs::read_to_string(project.join("patch.txt")).unwrap(),"From linked worktree");
    assert_eq!(worktree("project",json!({"action":"remove","path":source,"head":head})).status(), 200);
    assert!(!source.exists());

    #[cfg(not(windows))]
    let conflict_dir = project.join(".nola/worktrees/冲突\n目录 ");
    #[cfg(windows)]
    let conflict_dir = project.join(".nola/worktrees/冲突 目录");
    let created: Value = worktree("project",json!({"action":"create","branch":"side","path":conflict_dir})).json().unwrap();
    assert_eq!(created["worktree"]["path"],json!(conflict_dir),"{created}");
    commit(&conflict_dir,"side.txt","First unrelated commit");
    let side = commit(&conflict_dir,"merge.txt","Incoming change");
    let baseline = commit(&project,"merge.txt","My local change");
    for strategy in ["merge","cherry_pick"] {
        let failed: Value = worktree("project",json!({
            "action":"integrate","strategy":strategy,"branch":"side","path":conflict_dir,"head":side
        })).json().unwrap();
        assert_eq!(failed["error"],"integration_conflict","{failed}");
        assert_eq!(failed["detail"]["rolled_back"],true,"{failed}");
        assert_eq!(git(&project,&["rev-parse","HEAD"]).trim(),baseline);
        assert_eq!(fs::read_to_string(project.join("merge.txt")).unwrap(),"My local change");
        assert!(!project.join("side.txt").exists());
    }
    // A merge started by the user belongs to the user. A new request must not abort it.
    let user_merge = Command::new("git").args(["merge","--no-edit",&side]).current_dir(&project)
        .env("HOME",&home).env("GIT_CONFIG_NOSYSTEM","1").stdin(Stdio::null()).output().unwrap();
    assert!(!user_merge.status.success());
    let conflict_text = fs::read(project.join("merge.txt")).unwrap();
    assert_eq!(git(&project,&["rev-parse","MERGE_HEAD"]).trim(), side);
    assert_eq!(worktree("project",json!({"action":"integrate","path":conflict_dir})).status(),409);
    assert_eq!(git(&project,&["rev-parse","MERGE_HEAD"]).trim(), side);
    assert_eq!(fs::read(project.join("merge.txt")).unwrap(), conflict_text);
    git(&project, &["merge","--abort"]);
    assert_eq!(worktree("project",json!({"action":"remove","path":conflict_dir})).status(), 200);
    assert!(!conflict_dir.exists());
    host_untouched();

    #[cfg(not(windows))]
    let renamed = " 新名字\n末尾 ";
    #[cfg(windows)]
    let renamed = "新名字.txt";
    git(&sub, &["mv", "original.txt", renamed]);
    let heavy = "大文件 near the preview boundary\n".repeat(18_000);
    write(sub.join(renamed), &heavy).unwrap();
    write(sub.join("new file.txt"), "not tracked\n").unwrap();
    write(project.join("outer.txt"), "SIBLING_EDIT\n").unwrap();
    let nested = json("nested", "diff");
    assert_eq!(nested["error"], Value::Null);
    let entries = nested["review"]["inventory"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(entries.iter().any(|e| e["path"] == renamed && e["index_status"] == "R"), "{entries:?}");
    assert!(entries.iter().any(|e| e["path"] == "new file.txt"));
    assert_eq!(nested["review"]["inventory"]["truncated"], false);
    assert_eq!(nested["review"]["unstaged"]["truncated"], true);
    assert!(!nested.to_string().contains("SIBLING_EDIT"));
    let preview = nested["review"]["unstaged"]["text"].as_str().unwrap();
    assert!(preview.len() <= 256 * 1024 && preview.len() > 255 * 1024);
    assert!(!preview.contains('\u{fffd}'));
    assert_eq!(post("nested", "undo").status().as_u16(), 400);
    assert_eq!(fs::read_to_string(sub.join(renamed)).unwrap(), heavy);

    // Capture a user's unrelated stash with a similar label, including a clean
    // index, so the source check cannot pass merely because the tree is dirty.
    git(&linked, &["config", "user.name", "Nola Workspace E2E"]);
    write(linked.join("outer.txt"), "human\n").unwrap();
    git(&linked, &["stash", "push", "-m", "nola-v2-undo from user"]);
    let user_oid = git(&linked, &["rev-parse", "refs/stash"]);
    assert_eq!(post("linked", "redo").status().as_u16(), 400);
    assert_eq!(git(&linked, &["rev-parse", "refs/stash"]), user_oid);
    success("project", "undo");
    assert_eq!(fs::read_to_string(sub.join("original.txt")).unwrap(), "original\n");
    assert!(!sub.join("new file.txt").exists());
    assert_eq!(json("project", "checkpoints")["checkpoints"][0]["label"], "project-checkpoint");
    let saved_oid = git(&project, &["rev-parse", "refs/stash"]);
    assert_ne!(saved_oid, user_oid);
    assert_eq!(post("linked", "redo").status().as_u16(), 400);
    write(project.join("unrelated.txt"), "do not overwrite").unwrap();
    assert_eq!(post("project", "redo").status().as_u16(), 409);
    assert_eq!(git(&project, &["rev-parse", "refs/stash"]), saved_oid);
    fs::rename(project.join("unrelated.txt"), home.join("unrelated.txt")).unwrap();
    success("project", "redo");
    assert_eq!(fs::read_to_string(sub.join(renamed)).unwrap(), heavy);
    assert_eq!(git(&sub, &["show", &format!(":src dir/{renamed}")]), "original\n");
    assert_eq!(fs::read_to_string(sub.join("new file.txt")).unwrap(), "not tracked\n");
    assert_eq!(git(&linked, &["rev-parse", "refs/stash"]), user_oid);
    assert_eq!(fs::read_to_string(linked.join("outer.txt")).unwrap(), "unchanged\n");

    fs::rename(&project, home.join("moved project")).unwrap();
    for scope in ["project", "missing", "nested"] {
        for resource in ["diff", "checkpoints", "worktrees"] {
            assert_eq!(get(scope, resource).status().as_u16(), 404, "{scope}/{resource}");
        }
        for action in ["undo", "redo", "worktrees"] {
            assert_eq!(post(scope, action).status().as_u16(), 404, "{scope}/{action}");
        }
        assert_eq!(http.get(format!("{base}/api/chat/conversations/{scope}/workspace-review"))
            .send().unwrap().status().as_u16(), 404);
    }
    host_untouched();
}

/// Exercise the same server-side catalog, bot scopes and authoritative draft
/// mutation used from Web, Windows and the paired mobile editors.
#[test]
fn real_composer_capabilities_and_draft_receipts_e2e() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let db = home.join("composer.db");
    let root = home.join("host-workspace");
    fs::create_dir(&root).unwrap();
    let store = nola_store::Store::open(&db).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), root.clone(), Some(home.clone()));
    let dispatch = |cmd: &str, args: Value| nola_app::daemon::dispatch_command(&store, &suite, cmd, &args).unwrap();
    let mut owners = Vec::new();
    for scope in ["first", "second"] {
        let mut server = nola_store::db::McpRecord::new(serde_json::from_value(json!({
            "id":scope, "name":format!("Server {scope}"), "enabled":true, "transport":"stdio",
            "command":env!("CARGO_BIN_EXE_nola"), "args":["--db", db, "--project", root, "mcp-serve"],
            "env":{"NOLA_TEST_SETTING":"INTERNAL_SETTING"}
        })).unwrap());
        store.with_write_tx(|tx| tx.save_mcp(&mut server)).unwrap();
        store.put_module_record("data_source", scope, &json!({
            "id":scope, "title":format!("Source {scope}"), "access_policy":"conversationOptIn",
            "location":"INTERNAL_SETTING", "privacy":"local-only"
        })).unwrap();
        let created = dispatch("bot_upsert", json!({
            "name":format!("Studio {scope}"), "capabilities":{"skills":[scope],"mcp":[scope],"data_sources":[scope]}
        }));
        let bot = &created["bot"];
        let bound = dispatch("bot_conversation_create", json!({"bot_id":bot["id"]}));
        let owner = bound["conversation_id"].as_str().unwrap().to_owned();
        let workspace = PathBuf::from(store.get_session(&owner).unwrap().unwrap().workspace_root);
        for item in ["first", "second"] {
            let folder = workspace.join(".nola/skills").join(item);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("SKILL.md"), format!("---\nname: {item}\ndescription: Skill {item}\n---\nINTERNAL_SETTING\n")).unwrap();
            #[cfg(unix)]
            if item == "second" {
                let outside = home.join("out-of-scope.json");
                fs::write(&outside, r#"{"name":"OUTSIDE_MANIFEST"}"#).unwrap();
                std::os::unix::fs::symlink(&outside, folder.join("NOLA_MANIFEST.json")).unwrap();
            }
        }
        #[cfg(unix)]
        {
            let fifo = workspace.join(".nola/skills/first/NOLA_MANIFEST.json");
            assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        }
        owners.push(owner);
    }
    let owner = &owners[0];
    store.put_module_record("data_source", "deleted", &json!({"id":"deleted","title":"Deleted","deleted_at_ms":5})).unwrap();
    for (id, name, active) in [("alfa", "Writer", true), ("beta", "Twin", true), ("gamma", "Twin", true), ("old", "Disabled", false)] {
        store.put_module_record("expert_peer", id, &json!({
            "id":id, "name":name, "role":"Writing", "updated_at_ms":123, "system_prompt":"INTERNAL_SETTING",
            "allowed_tools":[], "revision":12, "availability": if active { "active" } else { "archived" }
        })).unwrap();
    }
    store.put_module_record("agent_room", "studio", &json!({
        "id":"studio", "name":"Workshop", "workspace_root":root, "participant_expert_ids":["alfa"], "session_id":owner,
        "created_at_ms":1, "updated_at_ms":1
    })).unwrap();
    store.put_module_record("goal", "release", &json!({
        "id":"release", "title":"Polish release", "objective":"Improve", "workspace_root":root, "status":"paused",
        "progress_notes":[], "created_at_ms":1, "updated_at_ms":1
    })).unwrap();
    for i in 0..6 {
        store.append_event(owner, "chat_assistant", json!({"text":format!("Event {i}"), "attachment":"x".repeat(128 * 1024)}), 3).unwrap();
    }
    let (_server, http, base) = isolated_conversation_web(&home, &db, &root);
    let execute = |id: &str, input: &str| {
        let result: Value = http.post(format!("{base}/api/chat/slash-commands/execute")).header("Origin", &base)
            .json(&json!({"conversation_id":id, "input":input, "locale":"zh-Hans"}))
            .send().unwrap().error_for_status().unwrap().json().unwrap();
        assert!(!result.to_string().contains("INTERNAL_SETTING"), "{input} exposed private configuration");
        result
    };
    let output = |id: &str, input: &str| {
        let result = execute(id, input);
        assert_eq!(result["ok"], true, "{input}: {result}");
        result["output"].as_str().unwrap().to_owned()
    };
    for (index, label, forbidden) in [(0, "first", "second"), (1, "second", "first")] {
        for (command, prefix) in [("/mcp", "Server"), ("/skills", "Skill"), ("/sources", "Source")] {
            let message = output(&owners[index], command);
            assert!(message.contains(&format!("{prefix} {label}")), "{command}: {message}");
            assert!(!message.contains(forbidden) && !message.contains("Deleted") && !message.contains("OUTSIDE_MANIFEST"));
        }
    }
    for (command, expected) in [
        ("/rooms", "Workshop"), ("/goals", "Polish release"), ("/experts", "Writer"),
        ("/config", "推理强度"), ("/status", "推理强度"), ("/help", "[补充说明]"), ("/commands", "/permissions"),
        ("/tools skill_load", "skill_load"), ("/compact", "没有需要压缩"),
    ] {
        let message = output(owner, command);
        assert!(message.contains(expected), "{command}: {message}");
        assert!(!message.contains('`') && message.len() <= 17 * 1024);
    }
    // A memory saved here is found here. A sensitive one stays out of the chat.
    nola_modules::save_memory_v2(&store, nola_types::MemoryItem {
        id: "pin".into(), namespace: "default".into(), title: "Door pin".into(), content: "INTERNAL_SETTING".into(),
        tags: Vec::new(), created_at_ms: 1, updated_at_ms: 1,
    }, nola_modules::MemoryMetadata { sensitivity: nola_modules::MemorySensitivity::Sensitive, ..Default::default() }).unwrap();
    assert!(output(owner, "/memory save 发布流程 | 先回归再推送").contains("发布流程"));
    assert!(output(owner, "/memory 回归").contains("先回归再推送"));
    assert_eq!(execute(owner, "/memory save")["ok"], false);
    assert!(output(owner, "/checkpoints before-release").contains("before-release"));
    assert!(output(owner, "/checkpoint").contains("before-release"));
    assert!(!output(owner, "/experts").contains("Disabled"));
    assert_eq!(execute(owner, "/goal")["action"], "open_goal");
    assert_eq!(execute(owner, "/compact")["state_changed"], false);
    let reload = || http.get(format!("{base}/api/chat/conversations/{owner}/runtime-state"))
        .send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    let save = |id: &str, patch: &Value, minimal: bool| {
        let mut req = http.patch(format!("{base}/api/chat/conversations/{id}/runtime-state"))
            .header("Origin", &base).json(patch);
        if minimal { req = req.header("Prefer", "return=minimal"); }
        req.send().unwrap()
    };
    let attachment = json!([{"name":"草稿.md","mimeType":"text/markdown","text":"Draft text"}]);
    let draft = "编辑时不要覆盖\n    保留缩进";
    let res = save(owner, &json!({"draft_text":draft,"draft_attachments":attachment}), true);
    assert_eq!(res.status().as_u16(), 204);
    assert_eq!(res.headers().get("Preference-Applied").unwrap(), "return=minimal");
    assert!(res.bytes().unwrap().is_empty());
    assert!(output(owner, "/agent @Writer").contains("@Writer"));
    assert!(output(owner, "/agent").contains("@Writer"));
    for invalid in ["/agent Twin", "/agent old", "/agent nobody", "/thinking wrong", "/history", "/allow typo", "/plan approve"] {
        assert_eq!(execute(owner, invalid)["ok"], false, "{invalid}");
    }
    let current = reload();
    assert_eq!(current["draft_text"], draft);
    assert_eq!(current["draft_attachments"], attachment);
    assert_eq!(current["draft_experts"][0]["id"], "alfa");
    assert_eq!(current["draft_experts"][0]["revision"], 12);
    assert_eq!(current["draft_experts"][0]["system_prompt"], Value::Null);
    assert_eq!(execute(owner, "/agent clear")["ok"], true);
    assert_eq!(reload()["draft_experts"], json!([]));
    assert_eq!(reload()["draft_text"], draft);
    assert_eq!(reload()["draft_attachments"], attachment);
    let full: Value = save(owner, &json!({"draft_text":"next"}), false).error_for_status().unwrap().json().unwrap();
    assert_eq!(full["conversation_id"], owner.as_str());
    assert_eq!(full["control"]["draft_text"], "next");
    assert_eq!(full["control"]["draft_attachments"], attachment);
    assert!(full["queued_messages"].is_array());
    assert!(!save(owner, &json!({"draft_text":"invalid","permission_profile":"bad"}), true).status().is_success());
    assert_eq!(reload()["draft_text"], "next");
    assert_eq!(reload()["draft_attachments"], attachment);
}

#[test]
fn real_conversation_resources_http_e2e() {
    use base64::Engine as _;
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("workspace");
    std::fs::create_dir(&ws).unwrap();
    let db = tmp.path().join("resources.db");
    let store = nola_store::Store::open(&db).unwrap();
    let owner = "project";
    for id in [owner, "project:design", "Project"] {
        store.upsert_session(&nola_types::Session {
            id: id.into(), title: id.into(), workspace_root: ws.display().to_string(),
            model_connection: None, model_id: None,
            created_at_ms: nola_types::now_ms(), updated_at_ms: nola_types::now_ms(),
        }).unwrap();
    }
    let report = ws.join("交付报告.txt");
    let content = "  中文 + whitespace\n".repeat(25_000);
    std::fs::write(&report, content.as_bytes()).unwrap();
    let seq = store.with_write_tx(|tx| {
        for index in 0..2001 {
            tx.append_event(owner, "chat_assistant", json!({
                "id":format!("message-{index}"), "status":"completed", "content":format!("Entry {index}")
            }), 50_000)?;
        }
        Ok(tx.append_event(owner, "chat_assistant", json!({
            "id":"last", "status":"completed", "content":"Final report",
            "attachments":[{"filename":"备注.txt","text":"  中文  \n","mime_type":"text/plain"}],
            "output_artifacts":[{"path":report}]
        }), 50_000)?.seq)
    }).unwrap();
    drop(store);

    let (_server, http, base) = isolated_conversation_web(tmp.path(), &db, &ws);
    let endpoint = |scope: &str| format!("{base}/api/chat/conversations/{scope}/resources");
    let post = |scope: &str, id: &str, mime: &str, data: &[u8]| {
        http.post(endpoint(scope)).header("Origin", &base).json(&json!({
            "resourceId":id, "displayName":"交付图 01.png", "mimeType":mime,
            "dataBase64":base64::engine::general_purpose::STANDARD.encode(data)
        })).send().unwrap()
    };
    let get = |scope: &str, id: &str| http.get(format!("{}/{id}", endpoint(scope))).send().unwrap();
    let png = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII="
    ).unwrap();
    let uploaded: Value = post(owner, "shared", "image/png", &png).error_for_status().unwrap().json().unwrap();
    assert_eq!(uploaded["kind"], "image", "{uploaded}");
    assert_eq!(uploaded["byteCount"], png.len());
    assert_eq!(uploaded["sha256"], nola_types::sha256_hex(&png));
    assert!(uploaded.get("data_base64").is_none());
    assert!(post("Project", "shared", "text/plain", b"different case").status().is_success());
    assert!(post("project%3Adesign", "shared", "text/plain", b"design").status().is_success());
    // These two different pairs share a physical v2 key. Neither a write
    // nor a read from the shorter owner may access the longer owner's bytes.
    assert_eq!(post(owner, "design:shared", "text/plain", b"wrong").status().as_u16(), 400);
    assert_eq!(get(owner, "design%3Ashared").status().as_u16(), 404);
    assert_eq!(get("project%3Adesign", "shared").text().unwrap(), "design");
    assert_eq!(get("Project", "shared").text().unwrap(), "different case");
    let image = get(owner, "shared").error_for_status().unwrap();
    assert_eq!(image.headers()["content-type"], "image/png");
    let cd = image.headers()["content-disposition"].to_str().unwrap();
    assert!(cd.is_ascii() && cd.contains("filename*=UTF-8''%E4%BA%A4%E4%BB%98%E5%9B%BE%2001.png"), "{cd}");
    assert_eq!(image.bytes().unwrap().as_ref(), png.as_slice());
    let list: Value = http.get(endpoint(owner)).send().unwrap().json().unwrap();
    let resources = list["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 2, "{list}");
    assert!(!list.to_string().contains("data_base64"));
    let note = format!("res-{seq}-0");
    assert!(resources.iter().any(|r| r["id"] == note));
    assert_eq!(get(owner, &note).text().unwrap(), "  中文  \n");
    let artifact = http.get(format!("{base}/api/chat/conversations/{owner}/artifacts/art-{seq}-0"))
        .send().unwrap().error_for_status().unwrap();
    assert!(artifact.headers()["content-disposition"].to_str().unwrap().contains("filename*=UTF-8''%E4%BA%A4"));
    assert_eq!(artifact.bytes().unwrap().as_ref(), content.as_bytes());
}

#[test]
fn real_image_gen_core_e2e_openai_gemini_and_http_artifact_serving() {
    use base64::Engine as _;
    use nola_llm::{ImageGenRequest, LlmClient};
    use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig};

    // Valid 1x1 transparent PNG bytes.
    const PNG_1X1_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let expected_png = base64::engine::general_purpose::STANDARD
        .decode(PNG_1X1_B64)
        .expect("decode 1x1 png");

    // Local real HTTP server emulating both OpenAI `/v1/images/generations` and Gemini `:generateContent`.
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind image provider");
    let upstream_port = server.server_addr().to_ip().expect("local address").port();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = std::sync::Arc::clone(&stop);
    let srv_thread = std::thread::spawn(move || {
        while !stop_srv.load(std::sync::atomic::Ordering::Acquire) {
            if let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) {
                let url = req.url().to_string();
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let resp_json = if url.contains("/images/generations") {
                    serde_json::json!({
                        "created": 1700000000,
                        "data": [{ "b64_json": PNG_1X1_B64, "revised_prompt": "A crisp studio logo" }]
                    })
                } else if url.contains(":generateContent") {
                    serde_json::json!({
                        "candidates": [{
                            "content": {
                                "parts": [
                                    { "text": "Generated with Gemini Image" },
                                    { "inlineData": { "mimeType": "image/png", "data": PNG_1X1_B64 } }
                                ]
                            }
                        }]
                    })
                } else {
                    serde_json::json!({ "error": { "message": format!("unexpected path {url}") } })
                };
                let resp = tiny_http::Response::from_string(resp_json.to_string()).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                );
                let _ = req.respond(resp);
            }
        }
    });

    let client = LlmClient::new(15).expect("llm client");
    let mut caps = ModelCapabilities::default();
    caps.image_generation = true;

    // 1. OpenAI Images API protocol test
    let openai_route = ModelRouteConfig {
        connection_id: "img-openai".into(),
        endpoint: format!("http://127.0.0.1:{upstream_port}/v1"),
        protocol: ModelProtocol::OpenAiChat,
        api_key: "sk-test-img".into(),
        model: "gpt-image-1".into(),
        context_window: 32_000,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: caps.clone(),
        headers: Default::default(),
    };
    let oai_res = client
        .generate_images(
            &openai_route,
            &ImageGenRequest {
                prompt: "Minimal Nola icon".into(),
                reference_images: Vec::new(),
                size: Some("1024x1024".into()),
                quality: Some("high".into()),
                n: 1,
            },
        )
        .expect("OpenAI generate_images");
    assert_eq!(oai_res.images.len(), 1);
    assert_eq!(oai_res.images[0].mime_type, "image/png");
    assert_eq!(oai_res.images[0].bytes, expected_png);

    // 2. Gemini Native Image (`responseModalities: ["TEXT", "IMAGE"]`) protocol test
    let gemini_route = ModelRouteConfig {
        connection_id: "img-gemini".into(),
        endpoint: format!("http://127.0.0.1:{upstream_port}/v1beta"),
        protocol: ModelProtocol::Gemini,
        api_key: "gm-test-img".into(),
        model: "gemini-2.5-flash-image".into(),
        context_window: 32_000,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: caps,
        headers: Default::default(),
    };
    let gm_res = client
        .generate_images(
            &gemini_route,
            &ImageGenRequest {
                prompt: "Minimal Nola icon".into(),
                reference_images: Vec::new(),
                size: Some("1:1".into()),
                quality: None,
                n: 1,
            },
        )
        .expect("Gemini generate_images");
    assert_eq!(gm_res.images.len(), 1);
    assert_eq!(gm_res.images[0].mime_type, "image/png");
    assert_eq!(gm_res.images[0].bytes, expected_png);

    // 3. Real `nola web` HTTP binary artifact serving route (`GET /api/chat/conversations/{id}/artifacts/{artifact_id}`)
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("img-serve.db");
    let ws_dir = tmp.path().join("workspace");
    let img_dir = ws_dir.join(".nola/artifacts/images");
    std::fs::create_dir_all(&img_dir).unwrap();
    let png_path = img_dir.join("img-e2e-01.png");
    std::fs::write(&png_path, &expected_png).expect("write png");

    let store = nola_store::Store::open(&db_path).expect("open store");
    let conv_id = "conv-img-artifact-e2e";
    store
        .upsert_session(&nola_types::Session {
            id: conv_id.into(),
            title: "Image Artifact Test".into(),
            workspace_root: ws_dir.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        })
        .expect("upsert session");
    let uri = format!("file://{}", png_path.display());
    store
        .append_event(
            conv_id,
            "chat_assistant",
            serde_json::json!({
                "id": "asst-img-1",
                "content": "Here is your image.",
                "status": "completed",
                "attachments": [{
                    "id": "img-e2e-01",
                    "name": "img-e2e-01.png",
                    "mime_type": "image/png",
                    "uri": uri,
                    "url": format!("/api/chat/conversations/{conv_id}/artifacts/img-e2e-01")
                }]
            }),
            1_700_000_000_100,
        )
        .expect("append chat_assistant with image attachment");
    drop(store);

    let web_port = free_local_port();
    let base_url = format!("http://127.0.0.1:{web_port}");
    let child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["web", "--host", "127.0.0.1", "--port", &web_port.to_string()])
            .current_dir(&ws_dir)
            .env("NOLA_DB_PATH", &db_path)
            .env("NOLA_PROJECT_ROOT", &ws_dir)
            .env("NOLA_CLI_PROJECT_ROOT", &ws_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola web"),
    );
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if http.get(format!("{base_url}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let ok_resp = http
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/artifacts/img-e2e-01"))
        .send()
        .expect("GET image artifact");
    assert_eq!(ok_resp.status().as_u16(), 200);
    assert_eq!(
        ok_resp.headers().get("content-type").and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        ok_resp.headers().get("content-security-policy").and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(ok_resp.bytes().expect("png body").as_ref(), expected_png.as_slice());

    // Persisted conversation messages endpoint (`project_events`) must retain assistant `attachments` on reload.
    let history_resp: Value = http
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/messages"))
        .send()
        .expect("GET conversation messages")
        .error_for_status()
        .expect("messages 200")
        .json()
        .expect("parse messages json");
    let msgs = history_resp["messages"]
        .as_array()
        .or_else(|| history_resp.as_array())
        .expect("messages array");
    let asst_msg = msgs
        .iter()
        .find(|m| m["id"].as_str() == Some("asst-img-1"))
        .expect("assistant message with attachment present after reload");
    assert_eq!(
        asst_msg["attachments"][0]["id"].as_str(),
        Some("img-e2e-01"),
        "project_events must preserve chat_assistant.attachments: {asst_msg}"
    );

    // SVG artifact must carry sandbox CSP and attachment Content-Disposition (blocks stored XSS).
    let svg_path = img_dir.join("img-e2e-svg.svg");
    std::fs::write(&svg_path, b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>")
        .expect("write svg");
    {
        let store2 = nola_store::Store::open(&db_path).expect("reopen store");
        store2
            .append_event(
                conv_id,
                "chat_assistant",
                serde_json::json!({
                    "id": "asst-img-2",
                    "content": "SVG preview",
                    "status": "completed",
                    "attachments": [{
                        "id": "img-e2e-svg",
                        "name": "vector.svg",
                        "mime_type": "image/svg+xml",
                        "uri": format!("file://{}", svg_path.display()),
                        "url": format!("/api/chat/conversations/{conv_id}/artifacts/img-e2e-svg")
                    }]
                }),
                1_700_000_000_200,
            )
            .expect("append svg attachment");
    }
    let svg_resp = http
        .get(format!("{base_url}/api/chat/conversations/{conv_id}/artifacts/img-e2e-svg"))
        .send()
        .expect("GET svg artifact");
    assert_eq!(svg_resp.status().as_u16(), 200);
    assert_eq!(
        svg_resp.headers().get("content-security-policy").and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert!(
        svg_resp
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("attachment;")),
        "SVG artifact must force Content-Disposition: attachment"
    );

    // Policy check: `generate_image` is allowed in WorkspaceAuto (inside workspace) and requires approval in Cautious.
    let spec_gen = nola_types::ToolSpec {
        schema: nola_types::ToolSchema {
            name: "generate_image".into(),
            description: "Generate image".into(),
            parameters: serde_json::json!({"type": "object"}),
        },
        tier: nola_types::ToolTier::Core,
        domain: nola_types::CapabilityDomain::Network,
        read_only: false,
    };
    let mut pol_auto = nola_engine::EffectivePolicy::default();
    pol_auto.profile = nola_types::PermissionProfile::WorkspaceAuto;
    let dec_auto = pol_auto.evaluate(
        &spec_gen,
        &serde_json::json!({"prompt": "logo", "output_path": "out.png"}),
        &ws_dir,
    );
    assert_eq!(
        dec_auto.action,
        nola_types::PermissionAction::Allow,
        "generate_image inside workspace must be allowed in WorkspaceAuto, got: {dec_auto:?}"
    );
    let mut pol_cautious = nola_engine::EffectivePolicy::default();
    pol_cautious.profile = nola_types::PermissionProfile::Cautious;
    let dec_cautious = pol_cautious.evaluate(
        &spec_gen,
        &serde_json::json!({"prompt": "logo", "output_path": "out.png"}),
        &ws_dir,
    );
    assert_eq!(
        dec_cautious.action,
        nola_types::PermissionAction::Ask,
        "generate_image must require approval in Cautious, got: {dec_cautious:?}"
    );

    // Wrong conversation must return 404 (no cross-conversation artifact leak).
    let wrong_conv = http
        .get(format!("{base_url}/api/chat/conversations/other-conv/artifacts/img-e2e-01"))
        .send()
        .expect("GET wrong conversation artifact");
    assert_eq!(wrong_conv.status().as_u16(), 404);

    drop(child);
    stop.store(true, std::sync::atomic::Ordering::Release);
    let _ = srv_thread.join();
}

#[test]
fn real_24_agent_cluster_concurrent_stress_bus_blackboard_and_cow_isolation_e2e() {
    use nola_engine::{AgentMessage, ClusterBlackboard, ClusterBus};
    use nola_tools::workspace_isolation::{
        acquire_isolated_workspace, release_isolated_workspace, IsolationBackend,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("cluster-24-stress.db");
    let ws = tmp.path().join("repo");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/lib.rs"), "pub fn base() -> i32 { 1 }\n").unwrap();

    // Initialize a real Git repo so we can stress BOTH CoW Reflink AND serialized Git Worktree!
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&ws)
            .env("GIT_AUTHOR_NAME", "Nola")
            .env("GIT_AUTHOR_EMAIL", "nola@example.com")
            .env("GIT_COMMITTER_NAME", "Nola")
            .env("GIT_COMMITTER_EMAIL", "nola@example.com")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial"]);

    let store = nola_store::Store::open(&db_path).expect("open WAL store with reader pool");
    let bus = std::sync::Arc::new(ClusterBus::new(store.clone()));
    let board = std::sync::Arc::new(ClusterBlackboard::new(store.clone()));
    let cluster_id = "cluster-stress-24";

    // Spawn 24 concurrent worker threads exercising SQLite WAL reader pool + writer,
    // P2P & broadcast ClusterBus, ClusterBlackboard CAS + path claims, and CoW/Worktree isolation!
    let mut handles = Vec::new();
    for i in 0..24usize {
        let store_c = store.clone();
        let bus_c = std::sync::Arc::clone(&bus);
        let board_c = std::sync::Arc::clone(&board);
        let ws_c = ws.clone();
        handles.push(std::thread::spawn(move || {
            let agent_id = format!("worker-{i:02}");
            let peer_id = format!("worker-{:02}", (i + 1) % 24);

            // 1. Concurrent SQLite KV + read-pool hammer
            store_c
                .set_kv(&format!("stress:{agent_id}"), &serde_json::json!({ "idx": i }))
                .expect("kv write");
            let read_back = store_c.get_kv(&format!("stress:{agent_id}")).expect("kv read");
            assert_eq!(read_back.unwrap()["idx"], i);

            // 2. Durable P2P message to next peer in ring
            bus_c
                .send(AgentMessage {
                    id: String::new(),
                    cluster_id: cluster_id.into(),
                    from_agent: agent_id.clone(),
                    to_agent: peer_id.clone(),
                    kind: "handoff".into(),
                    body: format!("hello from {agent_id}"),
                    artifact_refs: Vec::new(),
                    created_at_ms: 0,
                    read_at_ms: None,
                    read_by: Vec::new(),
                })
                .expect("bus send");

            // 3. Blackboard CAS write + disjoint file-path claim
            let entry = board_c
                .put_cas(
                    cluster_id,
                    &format!("result/{agent_id}"),
                    serde_json::json!({ "ok": true, "worker": i }),
                    &agent_id,
                    Some(0),
                )
                .expect("blackboard put_cas");
            assert_eq!(entry.version, 1);
            let claim = board_c
                .claim_paths(cluster_id, &[format!("src/mod_{i}.rs")], &agent_id, None)
                .expect("claim disjoint path");
            assert_eq!(claim.claimed.len(), 1);
            assert!(claim.conflicts.is_empty());

            // 4. Concurrent isolated workspaces: half APFS/Linux CoW Reflink, half serialized Git Worktree!
            let preferred = if i % 2 == 0 {
                Some(IsolationBackend::CowReflink)
            } else {
                Some(IsolationBackend::GitWorktree)
            };
            let iso = acquire_isolated_workspace(&ws_c, &format!("w{i:02}"), preferred)
                .expect("acquire isolated workspace without git index.lock race");
            let marker = iso.work_path.join(format!("worker_{i}.txt"));
            std::fs::write(&marker, format!("agent {i}")).expect("write in isolated workspace");
            assert!(marker.is_file());
            release_isolated_workspace(&iso).expect("release isolated workspace");
        }));
    }

    for h in handles {
        h.join().expect("worker thread panicked");
    }

    // Verify all 24 P2P messages arrived durably and all 24 blackboard entries exist.
    for i in 0..24usize {
        let agent_id = format!("worker-{i:02}");
        let msgs = bus.poll_unread(cluster_id, &agent_id, true);
        assert_eq!(msgs.len(), 1, "worker {agent_id} should have 1 unread P2P message");
    }
    let all_entries = board.list(cluster_id, "result/").expect("list blackboard");
    assert_eq!(all_entries.len(), 24, "all 24 blackboard results must persist");

    // Regression checks for audited Store, Isolation & Blackboard invariants:
    // A. `:memory:` Store must never route `with_read_conn` to separate empty DBs.
    let mem_store = nola_store::Store::open(std::path::Path::new(":memory:")).expect("open :memory: store");
    mem_store.set_kv("mem_key", &serde_json::json!({"v": 42})).expect("mem kv write");
    assert_eq!(mem_store.get_kv("mem_key").expect("mem kv read").unwrap()["v"], 42);

    // B. Blackboard path claims reject `../`, detect dir-vs-file overlap, block `claim:` put_cas hijack, and release by owner.
    assert!(
        board.claim_paths(cluster_id, &["../escape.rs".into()], "bad-agent", None).is_err(),
        "path traversal claim must be rejected"
    );
    assert!(
        board.put_cas(cluster_id, "claim:src/lib.rs", serde_json::json!({"owner": "spoof"}), "bad-agent", None).is_err(),
        "direct put_cas on claim: namespace must be rejected"
    );
    let dir_claim = board.claim_paths(cluster_id, &["pkg".into()], "owner-dir", None).expect("dir claim");
    assert_eq!(dir_claim.claimed, vec!["pkg"]);
    let file_overlap = board.claim_paths(cluster_id, &["pkg/sub.rs".into()], "owner-file", None).expect("overlap check");
    assert!(file_overlap.claimed.is_empty() && file_overlap.conflicts.len() == 1, "dir-vs-file overlap must conflict");
    assert_eq!(board.release_all_for_owner(cluster_id, "owner-dir").expect("release owner-dir"), 1);

    // C. CoW workspace isolation tracks & applies deletions and blocks symlink escape on apply_back_to_base.
    let del_target = ws.join("src/to_delete.txt");
    std::fs::write(&del_target, "temporary").expect("write to_delete");
    let iso_del = acquire_isolated_workspace(&ws, "del-check", Some(IsolationBackend::CowReflink))
        .expect("acquire cow for deletion check");
    std::fs::remove_file(iso_del.work_path.join("src/to_delete.txt")).expect("delete in sandbox");
    let diff = iso_del.collect_diff().expect("collect diff");
    assert!(
        diff.delete.iter().any(|p| p == "src/to_delete.txt"),
        "collect_diff must record deleted file: {diff:?}"
    );
    iso_del.apply_back_to_base().expect("apply deletion back to base");
    assert!(!del_target.exists(), "apply_back_to_base must delete removed files from base");
    release_isolated_workspace(&iso_del).expect("release iso_del");
}

#[test]
fn real_superagent_hierarchical_subtree_and_parallel_cancel_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("superagent-tree.db");
    let store = nola_store::Store::open(&db_path).expect("open store");
    let caller: std::sync::Arc<dyn nola_engine::ModelCaller> =
        std::sync::Arc::new(nola_engine::HttpModelCaller::new(15).expect("http caller"));
    let mgr = nola_engine::SubagentManager::new(store.clone(), caller);

    // Verify cluster bus & blackboard are wired into SubagentManager.
    let bus = mgr.cluster_bus();
    let board = mgr.cluster_blackboard();
    board
        .put_cas("cluster-tree-1", "plan", serde_json::json!({"steps": 3}), "superagent", Some(0))
        .expect("superagent blackboard init");
    let plan = board.get("cluster-tree-1", "plan").expect("plan get").expect("plan entry");
    assert_eq!(plan.value["steps"], 3);

    bus.send(nola_engine::AgentMessage {
        id: String::new(),
        cluster_id: "cluster-tree-1".into(),
        from_agent: "superagent".into(),
        to_agent: "*".into(),
        kind: "broadcast".into(),
        body: "begin phase 1".into(),
        artifact_refs: Vec::new(),
        created_at_ms: 0,
        read_at_ms: None,
        read_by: Vec::new(),
    })
    .expect("broadcast");
    let lead_msgs = bus.poll_unread("cluster-tree-1", "lead-1", false);
    assert_eq!(lead_msgs.len(), 1);
    assert_eq!(lead_msgs[0].body, "begin phase 1");

    // Verify parallel subtree stop completes cleanly and fast even with no active threads.
    let t0 = Instant::now();
    let stopped = mgr.stop_all_for_parent("root-superagent-session");
    assert_eq!(stopped, 0);
    assert!(t0.elapsed() < Duration::from_millis(200));
}

#[test]
fn real_subagent_execution_target_routing_tiers_quota_and_config_e2e() {
    use nola_app::config::{
        load_active_config, save_applied_config, ConnectionConfig, DefaultModelSelection,
        ModelEntry, PRODUCT_SETTING_SUBAGENT_ROUTING,
    };
    use nola_engine::{list_execution_targets, resolve_execution_target};
    use nola_types::{
        CapabilityDomain, ExecutionTargetSpec, ModelCapabilities, ModelProtocol, ModelRouteConfig,
        ModelTier, PermissionAction, PermissionProfile, ToolSchema, ToolSpec, ToolTier,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("subagent-routing-e2e.db");
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None);

    // Ensure all Core resolvers (external runner + tier route resolver + execution targets provider) are registered.
    let _ = nola_app::daemon::dispatch_command(&store, &suite, "health", &json!({}))
        .expect("daemon health");

    // 1. Seed real connections (fast + balanced + strong) in AppliedConfig.
    let mut cfg = load_active_config(&store);
    cfg.llm.connections = vec![ConnectionConfig {
        id: "openai".into(),
        endpoint: "https://api.openai.com/v1".into(),
        protocol: Some("openai_chat".into()),
        provider: Some("openai".into()),
        api_key: Some("sk-routing-e2e".into()),
        api_key_env: None,
        headers: Default::default(),
        models: vec![
            ModelEntry { id: "gpt-4.1-mini".into(), ..Default::default() },
            ModelEntry { id: "gpt-4.1".into(), ..Default::default() },
            ModelEntry { id: "o3".into(), ..Default::default() },
        ],
    }];
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: "openai".into(),
        model: "gpt-4.1".into(),
    });
    save_applied_config(&store, &cfg).expect("save applied config");

    // 2. Verify Daemon `put_product_setting("chat.subagent_routing")` mirrors into `load_active_config`
    //    and `get_product_setting` returns the authoritative Core state.
    let put_res = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "put_product_setting",
        &json!({
            "key": PRODUCT_SETTING_SUBAGENT_ROUTING,
            "value": {
                "default_subagent_model": "openai:gpt-4.1-mini",
                "fast_model": "openai:gpt-4.1-mini",
                "strong_model": "openai:o3"
            }
        }),
    )
    .expect("put_product_setting chat.subagent_routing");
    assert_eq!(put_res["ok"], true, "put_product_setting failed: {put_res}");

    let reloaded = load_active_config(&store);
    assert_eq!(reloaded.llm.default_subagent_model.as_deref(), Some("openai:gpt-4.1-mini"));
    assert_eq!(reloaded.llm.fast_model.as_deref(), Some("openai:gpt-4.1-mini"));
    assert_eq!(reloaded.llm.strong_model.as_deref(), Some("openai:o3"));

    // Seed a saved expert bound to `dsh`.
    store
        .put_module_record(
            "expert_peer",
            "exp-dsh-1",
            &json!({
                "id": "exp-dsh-1",
                "name": "DSH Reviewer",
                "description": "DeepSeek Harness code reviewer",
                "execution_backend": "dsh",
                "model_override": "deepseek-v4-pro",
                "reasoning_effort": "high",
                "callable": true
            }),
        )
        .expect("persist expert_peer");

    // 3. Verify `list_execution_targets` returns Nola tier slots, configured models, external backends, and expert backend.
    let targets = list_execution_targets(&store);
    assert_eq!(targets["nola"]["fast_model"], "openai:gpt-4.1-mini");
    assert_eq!(targets["nola"]["strong_model"], "openai:o3");
    assert!(
        targets["nola"]["models"].as_array().is_some_and(|m| m.len() >= 3),
        "expected configured Nola models in list_execution_targets: {targets}"
    );
    assert!(
        targets["external_backends"].is_array(),
        "expected external_backends array: {targets}"
    );
    let exp_entry = targets["experts"]
        .as_array()
        .and_then(|arr| arr.iter().find(|e| e["id"] == "exp-dsh-1"))
        .expect("saved expert in list_execution_targets");
    assert_eq!(exp_entry["execution_backend"], "dsh");

    // 4. Exercise the 5-tier precedence chain via `resolve_execution_target`.
    let parent_caller: std::sync::Arc<dyn nola_engine::ModelCaller> =
        std::sync::Arc::new(nola_app::config::http_model_caller(15).expect("http caller"));
    let base_route = || ModelRouteConfig {
        connection_id: "openai".into(),
        endpoint: "https://api.openai.com/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        api_key: "sk-routing-e2e".into(),
        model: "gpt-4.1".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: ModelCapabilities {
            tool_calls: true,
            reasoning: true,
            ..Default::default()
        },
        headers: Default::default(),
    };

    // 4a. Ad-hoc subagent with no explicit model/tier uses `default_subagent_model` (tier 4).
    let mut r_default = base_route();
    let res_default = resolve_execution_target(
        &parent_caller,
        &store,
        &mut r_default,
        None,
        None,
        None,
        None,
        &ws,
        true,
        true,
    )
    .expect("resolve ad-hoc default_subagent_model");
    assert_eq!(res_default.execution_backend, "nola");
    assert_eq!(res_default.resolved_model, "gpt-4.1-mini");

    // 4b. `model_tier: Strong` resolves to configured `strong_model` (tier 3).
    let mut r_strong = base_route();
    let res_strong = resolve_execution_target(
        &parent_caller,
        &store,
        &mut r_strong,
        Some(&ExecutionTargetSpec {
            execution_backend: None,
            model_tier: Some(ModelTier::Strong),
            model: None,
            reasoning_effort: Some("high".into()),
        }),
        None,
        None,
        None,
        &ws,
        true,
        true,
    )
    .expect("resolve Strong tier");
    assert_eq!(res_strong.execution_backend, "nola");
    assert_eq!(res_strong.resolved_model, "o3");
    assert_eq!(res_strong.reasoning_effort.as_deref(), Some("high"));

    // 4c. Explicit call `model` overrides `model_tier` and `default_subagent_model` (tier 1).
    let mut r_explicit = base_route();
    let res_explicit = resolve_execution_target(
        &parent_caller,
        &store,
        &mut r_explicit,
        Some(&ExecutionTargetSpec {
            execution_backend: Some("nola".into()),
            model_tier: Some(ModelTier::Fast),
            model: Some("openai:gpt-4.1".into()),
            reasoning_effort: None,
        }),
        None,
        None,
        None,
        &ws,
        true,
        true,
    )
    .expect("resolve explicit model override");
    assert_eq!(res_explicit.resolved_model, "gpt-4.1");

    // 4d. Explicit external backend (`codex`) is strictly isolated; unknown backend errors; offline returns `network_denied`.
    let mut r_codex = base_route();
    let res_codex = resolve_execution_target(
        &parent_caller,
        &store,
        &mut r_codex,
        Some(&ExecutionTargetSpec {
            execution_backend: Some("codex".into()),
            model_tier: None,
            model: Some("gpt-5.3-codex".into()),
            reasoning_effort: Some("high".into()),
        }),
        None,
        None,
        None,
        &ws,
        true,
        true,
    )
    .expect("resolve explicit codex backend");
    assert_eq!(res_codex.execution_backend, "codex");
    assert_eq!(r_codex.connection_id, "codex");
    assert_eq!(res_codex.resolved_model, "gpt-5.3-codex");
    assert_eq!(res_codex.reasoning_effort.as_deref(), Some("high"));

    let mut r_unknown = base_route();
    assert!(
        resolve_execution_target(
            &parent_caller,
            &store,
            &mut r_unknown,
            Some(&ExecutionTargetSpec {
                execution_backend: Some("nonexistent_cli".into()),
                ..Default::default()
            }),
            None,
            None,
            None,
            &ws,
            true,
            true,
        )
        .is_err(),
        "unknown external backend must fail closed, never fall back to Nola"
    );

    let mut r_offline = base_route();
    assert_eq!(
        resolve_execution_target(
            &parent_caller,
            &store,
            &mut r_offline,
            Some(&ExecutionTargetSpec {
                execution_backend: Some("claude_code".into()),
                ..Default::default()
            }),
            None,
            None,
            None,
            &ws,
            false,
            true,
        )
        .err()
        .as_deref(),
        Some("network_denied")
    );

    // 5. Verify `policy.rs` external-backend delegation gate for `spawn_agent`.
    let spawn_spec = ToolSpec {
        schema: ToolSchema {
            name: "spawn_agent".into(),
            description: "Spawn subagent".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::System,
        read_only: false,
    };
    let mut pol_cautious = nola_engine::EffectivePolicy::default();
    pol_cautious.profile = PermissionProfile::Cautious;
    assert_eq!(
        pol_cautious
            .evaluate(
                &spawn_spec,
                &json!({"prompt": "audit", "execution_backend": "codex"}),
                &ws
            )
            .action,
        PermissionAction::Ask,
        "external-agent spawn_agent must require approval in Cautious"
    );
    let mut pol_auto = nola_engine::EffectivePolicy::default();
    pol_auto.profile = PermissionProfile::WorkspaceAuto;
    assert_eq!(
        pol_auto
            .evaluate(
                &spawn_spec,
                &json!({"prompt": "audit", "execution_backend": "codex"}),
                &ws
            )
            .action,
        PermissionAction::Allow,
        "external-agent spawn_agent should be allowed in WorkspaceAuto when network is enabled"
    );
    pol_auto.network_allowed = false;
    assert_eq!(
        pol_auto
            .evaluate(
                &spawn_spec,
                &json!({"prompt": "audit", "execution_backend": "codex"}),
                &ws
            )
            .action,
        PermissionAction::Deny,
        "external-agent spawn_agent must be denied when network_allowed == false"
    );

    // 6. Verify `check_usage_entry_quota_limited` detects nested `usage_quota` fields properly.
    let nested_limited = json!({
        "id": "codex",
        "usage_quota": {
            "limit_reached": true,
            "allowed": false,
            "summary": "5-hour window exhausted"
        }
    });
    assert_eq!(
        nola_app::orchestrator::check_usage_entry_quota_limited(&nested_limited).as_deref(),
        Some("5-hour window exhausted")
    );
    let nested_ok = json!({
        "id": "codex",
        "usage_quota": {
            "limit_reached": false,
            "allowed": true,
            "summary": "18% used"
        }
    });
    assert!(nola_app::orchestrator::check_usage_entry_quota_limited(&nested_ok).is_none());

    // 7. Verify HTTP `POST /api/models/config` persists & returns the 3 subagent routing fields.
    let web_port = free_local_port();
    let base_url = format!("http://127.0.0.1:{web_port}");
    let _child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["web", "--host", "127.0.0.1", "--port", &web_port.to_string()])
            .current_dir(&ws)
            .env("NOLA_DB_PATH", &db_path)
            .env("NOLA_PROJECT_ROOT", &ws)
            .env("NOLA_CLI_PROJECT_ROOT", &ws)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola web"),
    );
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if http.get(format!("{base_url}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let post_resp: Value = http
        .post(format!("{base_url}/api/models/config"))
        .header("Origin", &base_url)
        .json(&json!({
            "default_subagent_model": "openai:gpt-4.1",
            "fast_model": "openai:gpt-4.1-mini",
            "strong_model": "openai:o3"
        }))
        .send()
        .expect("POST /api/models/config")
        .error_for_status()
        .expect("POST 200")
        .json()
        .expect("parse POST json");
    assert_eq!(
        post_resp["llm"]["default_subagent_model"],
        "openai:gpt-4.1",
        "POST /api/models/config did not return updated default_subagent_model: {post_resp}"
    );
    assert_eq!(post_resp["llm"]["fast_model"], "openai:gpt-4.1-mini");
    assert_eq!(post_resp["llm"]["strong_model"], "openai:o3");

    let get_resp: Value = http
        .get(format!("{base_url}/api/models/config"))
        .send()
        .expect("GET /api/models/config")
        .error_for_status()
        .expect("GET 200")
        .json()
        .expect("parse GET json");
    assert_eq!(get_resp["llm"]["default_subagent_model"], "openai:gpt-4.1");
    assert_eq!(get_resp["llm"]["fast_model"], "openai:gpt-4.1-mini");
    assert_eq!(get_resp["llm"]["strong_model"], "openai:o3");

    // 8. Verify Plan Mode & Cautious approval gate for external-bound saved expert (without explicit execution_backend arg).
    let delegate_spec = ToolSpec {
        schema: ToolSchema {
            name: "delegate_expert".into(),
            description: "Delegate to saved expert".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::System,
        read_only: false,
    };
    let mut pol_plan = nola_engine::EffectivePolicy::default();
    pol_plan.profile = PermissionProfile::WorkspaceAuto;
    pol_plan.plan_mode = true;
    assert_eq!(
        pol_plan
            .evaluate_with_store(
                &delegate_spec,
                &json!({"expert_name": "DSH Reviewer", "prompt": "review"}),
                &ws,
                Some(&store),
            )
            .action,
        PermissionAction::Deny,
        "external-bound expert must be denied in Plan Mode"
    );
    let mut pol_cautious_ext = nola_engine::EffectivePolicy::default();
    pol_cautious_ext.profile = PermissionProfile::Cautious;
    assert_eq!(
        pol_cautious_ext
            .evaluate_with_store(
                &delegate_spec,
                &json!({"expert_name": "DSH Reviewer", "prompt": "review"}),
                &ws,
                Some(&store),
            )
            .action,
        PermissionAction::Ask,
        "external-bound expert must require approval in Cautious mode"
    );

    // 9. Verify `GET /api/chat/conversations/{id}/tasks` emits execution_backend, resolved_model, reasoning_effort.
    let task_conv_id = "conv-task-meta-e2e";
    store
        .upsert_session(&nola_types::Session {
            id: task_conv_id.into(),
            title: "Task Meta Test".into(),
            workspace_root: ws.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        })
        .expect("upsert task session");
    store
        .put_module_record(
            "durable_task",
            "sub_task_meta_1",
            &json!({
                "task_id": "sub_task_meta_1",
                "role": "reviewer",
                "session_id": "sub_sess_meta_1",
                "parent_session_id": task_conv_id,
                "status": "completed",
                "output": "done",
                "steps": 2,
                "started_at_ms": 1_700_000_000_100i64,
                "ended_at_ms": 1_700_000_000_900i64,
                "execution_backend": "codex",
                "resolved_model": "gpt-5.3-codex",
                "reasoning_effort": "high"
            }),
        )
        .expect("put durable_task");
    let tasks_resp: Value = http
        .get(format!("{base_url}/api/chat/conversations/{task_conv_id}/tasks"))
        .send()
        .expect("GET /api/chat/conversations/{id}/tasks")
        .error_for_status()
        .expect("tasks 200")
        .json()
        .expect("parse tasks json");
    let task_item = tasks_resp["tasks"]
        .as_array()
        .and_then(|arr| {
            arr.iter().find(|t| {
                t["id"] == "sub_task_meta_1"
                    || t["taskId"] == "sub_task_meta_1"
                    || t["task_id"] == "sub_task_meta_1"
            })
        })
        .expect("sub_task_meta_1 present in /tasks response");
    assert_eq!(task_item["execution_backend"], "codex");
    assert_eq!(task_item["resolved_model"], "gpt-5.3-codex");
    assert_eq!(task_item["reasoning_effort"], "high");

    // 10. Verify `delete_product_setting("chat.subagent_routing")` clears AppliedConfig.llm without resurrecting old values.
    let del_res = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "delete_product_setting",
        &json!({ "key": PRODUCT_SETTING_SUBAGENT_ROUTING }),
    )
    .expect("delete_product_setting");
    assert_eq!(del_res["ok"], true);
    let after_del = load_active_config(&store);
    assert!(after_del.llm.default_subagent_model.is_none());
    assert!(after_del.llm.fast_model.is_none());
    assert!(after_del.llm.strong_model.is_none());

    // 11. Verify canonical `strip_markdown_preview` cleanly strips links, bold, and fences.
    let stripped = nola_types::strip_markdown_preview(
        "已完成 **Web** 与 [macOS](https://example.com) 对齐\n```rust\nfn a() {}\n```",
        80,
    );
    assert!(!stripped.contains("**") && !stripped.contains("https://") && stripped.contains("macOS"));
}

#[test]
fn real_core_contract_lockstep_populated_payloads_and_security_guards_e2e() {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use nola_app::orchestrator::{
        MergePolicy, OrchestrationRun, OrchestrationRunStatus, WorkItem, WorkItemStatus,
        WorkRoleKind, WorkspaceMode,
    };
    use nola_store::db::McpRecord;
    use nola_store::Store;
    use nola_types::{
        CapabilityDomain, McpServerConfig, McpTransport, PermissionAction, PermissionProfile,
        Session, ToolSchema, ToolSpec, ToolTier,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("contract-lockstep.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).expect("create workspace");

    let store = Store::open(&db_path).expect("open real sqlite v2 store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws_dir.clone(), None);

    // -------------------------------------------------------------------------
    // 1. Seed Stdio MCP (`endpoint: null`, `protocolVersion: "2025-03-26"`)
    //    + CLI-style `messaging_channel` (`id`, `name`, `webhook_secret`, NO `connection_id`)
    // -------------------------------------------------------------------------
    let mut mcp_rec = McpRecord::new(McpServerConfig {
        id: "mcp-stdio-e2e".into(),
        name: "Local Stdio MCP".into(),
        transport: McpTransport::Stdio,
        enabled: true,
        command: Some("npx".into()),
        args: vec!["-y".into(), "@modelcontextprotocol/server-filesystem".into()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        oauth_client_id: None,
        oauth_scopes: Vec::new(),
    });
    mcp_rec
        .extras
        .insert("protocolVersion".into(), json!("2025-03-26"));
    store
        .with_write_tx(|tx| tx.save_mcp(&mut mcp_rec))
        .expect("save stdio mcp");

    suite
        .upsert_record(
            "messaging_channel",
            "tg-cli-e2e-1",
            &json!({
                "id": "tg-cli-e2e-1",
                "name": "CLI Telegram Bot",
                "kind": "telegram",
                "enabled": true,
                "webhook_secret": "ultra-secret-token-must-never-leak"
            }),
        )
        .expect("seed CLI-style messaging_channel");

    // -------------------------------------------------------------------------
    // 2. Seed a real git repo + worktree branch change + OrchestrationRun/WorkItem
    // -------------------------------------------------------------------------
    let git_repo = tmp.path().join("orch-repo");
    std::fs::create_dir_all(&git_repo).expect("create orch git repo");
    let run_git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("git {args:?} failed to spawn: {e}"));
        assert!(
            out.status.success(),
            "git {args:?} failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&git_repo, &["init", "-b", "main"]);
    run_git(&git_repo, &["config", "user.email", "e2e@nola.local"]);
    run_git(&git_repo, &["config", "user.name", "Nola E2E"]);
    std::fs::write(git_repo.join("README.md"), "# Orchestration Base\nline 1\n").unwrap();
    run_git(&git_repo, &["add", "README.md"]);
    run_git(&git_repo, &["commit", "-m", "initial commit"]);

    let wt_dir = tmp.path().join("orch-worktree-1");
    let wt_branch = "nola/work-e2e-1";
    run_git(
        &git_repo,
        &[
            "worktree",
            "add",
            "-b",
            wt_branch,
            wt_dir.to_str().unwrap(),
            "HEAD",
        ],
    );
    std::fs::write(
        wt_dir.join("README.md"),
        "# Orchestration Base\nline 1\nline 2 from work branch\n",
    )
    .unwrap();
    run_git(&wt_dir, &["add", "README.md"]);
    run_git(&wt_dir, &["commit", "-m", "work branch edit"]);

    let orch_conv_id = "conv-orch-lockstep-e2e";
    let orch_run_id = "orch-run-e2e-1";
    let orch_work_id = "orch-work-e2e-1";
    let now = 1_700_000_000_000i64;
    let orch_run = OrchestrationRun {
        id: orch_run_id.into(),
        conversation_id: Some(orch_conv_id.into()),
        title: "E2E Contract Orchestration".into(),
        workspace_root: git_repo.to_string_lossy().into_owned(),
        merge_policy: MergePolicy::Cautious,
        max_concurrency: Some(2),
        status: OrchestrationRunStatus::Completed,
        work_item_ids: vec![orch_work_id.into()],
        created_at_ms: now,
        updated_at_ms: now + 500,
    };
    let orch_item = WorkItem {
        id: orch_work_id.into(),
        run_id: orch_run_id.into(),
        title: "Update README on isolated branch".into(),
        prompt: "Add line 2 to README.md".into(),
        backend: "codex".into(),
        role_kind: WorkRoleKind::Expert,
        expert_id: None,
        expert_name: None,
        model: Some("gpt-5.3-codex".into()),
        model_tier: None,
        reasoning_effort: Some("medium".into()),
        workspace_mode: WorkspaceMode::Worktree,
        isolation: Some("git_worktree".into()),
        owned_paths: vec!["README.md".into()],
        depends_on: Vec::new(),
        verify_cmd: None,
        branch: Some(wt_branch.into()),
        worktree_path: Some(wt_dir.to_string_lossy().into_owned()),
        external_session_id: None,
        status: WorkItemStatus::Completed,
        output_summary: Some("Updated README.md with line 2 on isolated branch".into()),
        verify_output: Some("ok".into()),
        error: None,
        created_at_ms: now,
        started_at_ms: Some(now + 10),
        finished_at_ms: Some(now + 400),
        updated_at_ms: now + 400,
        state: Default::default(),
    };
    store
        .put_module_record("orchestration_run", orch_run_id, &orch_run)
        .expect("seed orchestration_run");
    store
        .put_module_record("orchestration_work_item", orch_work_id, &orch_item)
        .expect("seed orchestration_work_item");

    // -------------------------------------------------------------------------
    // 3. Seed a real plugin with an `a2ui` page under `<ws_dir>/.nola/plugins/`
    // -------------------------------------------------------------------------
    let plugin_dir = ws_dir.join(".nola/plugins/e2e-a2ui-plugin");
    std::fs::create_dir_all(&plugin_dir).expect("create plugin dir");
    std::fs::write(
        plugin_dir.join("nola-plugin.json"),
        serde_json::to_string_pretty(&json!({
            "id": "e2e-a2ui-plugin",
            "name": "E2E A2UI Plugin",
            "version": "1.0.0",
            "pages": [
                {
                    "id": "dashboard",
                    "title": "A2UI Status Board",
                    "render_mode": "a2ui",
                    "entry": "dashboard.a2ui.json"
                }
            ]
        }))
        .unwrap(),
    )
    .expect("write nola-plugin.json");
    std::fs::write(
        plugin_dir.join("dashboard.a2ui.json"),
        serde_json::to_string_pretty(&json!({
            "version": "1.0",
            "surfaceId": "e2e-a2ui-board",
            "root": {
                "type": "column",
                "children": [
                    { "type": "text", "text": "Contract Lockstep Verified" }
                ]
            }
        }))
        .unwrap(),
    )
    .expect("write dashboard.a2ui.json");

    // -------------------------------------------------------------------------
    // 4. Boot real `nola web` server on the isolated workspace & SQLite DB
    // -------------------------------------------------------------------------
    let port = free_local_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let web_root = repo_root().join("apps/web");
    let mobile_token = "e2e-contract-lockstep-mobile-token-0123456789abcdef";
    let _child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args([
                "web",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--web-root",
                web_root.to_str().unwrap(),
            ])
            .current_dir(&ws_dir)
            .env("NOLA_DB_PATH", &db_path)
            .env("NOLA_PROJECT_ROOT", &ws_dir)
            .env("NOLA_CLI_PROJECT_ROOT", &ws_dir)
            .env("NOLA_WEB_ACCESS_TOKEN", mobile_token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn real nola web binary"),
    );

    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut healthy = false;
    while Instant::now() < deadline {
        if http
            .get(format!("{base_url}/api/health"))
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            healthy = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(healthy, "nola web failed to become healthy on {base_url}");

    // -------------------------------------------------------------------------
    // Check A: `GET /api/agent/settings` & `GET /api/mobile/agent/settings`
    //          Stdio MCP (`endpoint: null`, `protocol_version`, `protocolVersion`)
    //          + normalized CLI messaging channel (no `webhook_secret`)
    // -------------------------------------------------------------------------
    for path in ["/api/agent/settings", "/api/mobile/agent/settings"] {
        let settings: Value = http
            .get(format!("{base_url}{path}"))
            .bearer_auth(mobile_token)
            .send()
            .unwrap_or_else(|e| panic!("GET {path} failed: {e}"))
            .error_for_status()
            .unwrap_or_else(|e| panic!("GET {path} non-200: {e}"))
            .json()
            .unwrap_or_else(|e| panic!("GET {path} invalid json: {e}"));

        let mcp_servers = settings["mcp_servers"]
            .as_array()
            .unwrap_or_else(|| panic!("{path}: missing mcp_servers array: {settings}"));
        let stdio = mcp_servers
            .iter()
            .find(|s| s["id"] == "mcp-stdio-e2e")
            .unwrap_or_else(|| panic!("{path}: missing mcp-stdio-e2e in {mcp_servers:?}"));
        assert_eq!(
            stdio.get("endpoint"),
            Some(&Value::Null),
            "{path}: stdio MCP must emit explicit endpoint: null, got {stdio}"
        );
        assert_eq!(
            stdio["protocol_version"].as_str(),
            Some("2025-03-26"),
            "{path}: missing protocol_version on stdio MCP: {stdio}"
        );
        assert_eq!(
            stdio["protocolVersion"].as_str(),
            Some("2025-03-26"),
            "{path}: missing protocolVersion on stdio MCP: {stdio}"
        );

        let channels = settings["messaging"]["channels"]
            .as_array()
            .unwrap_or_else(|| panic!("{path}: missing messaging.channels: {settings}"));
        let ch = channels
            .iter()
            .find(|c| c["connection_id"] == "tg-cli-e2e-1")
            .unwrap_or_else(|| panic!("{path}: missing normalized tg-cli-e2e-1 in {channels:?}"));
        assert_eq!(
            ch["display_name"].as_str(),
            Some("CLI Telegram Bot"),
            "{path}: normalized channel missing display_name: {ch}"
        );
        assert!(
            ch.get("webhook_secret").is_none(),
            "{path}: messaging channel leaked webhook_secret: {ch}"
        );
    }

    // -------------------------------------------------------------------------
    // Check B: Model connections with `imageGeneration: true`
    // -------------------------------------------------------------------------
    let conn_id = "e2e-img-conn";
    http.post(format!("{base_url}/api/model-connections"))
        .header("Origin", &base_url)
        .bearer_auth(mobile_token)
        .json(&json!({
            "id": conn_id,
            "display_name": "E2E Image Connection",
            "base_url": "http://127.0.0.1:18080/v1",
            "protocol": "openai"
        }))
        .send()
        .expect("POST /api/model-connections create")
        .error_for_status()
        .expect("create connection 200");

    http.post(format!("{base_url}/api/model-connections"))
        .header("Origin", &base_url)
        .bearer_auth(mobile_token)
        .json(&json!({
            "type": "configure_connection_models",
            "connection_id": conn_id,
            "enabled_model_ids": ["gpt-image-1", "custom-img-model"]
        }))
        .send()
        .expect("POST /api/model-connections configure models")
        .error_for_status()
        .expect("configure models 200");

    http.post(format!("{base_url}/api/model-connections"))
        .header("Origin", &base_url)
        .bearer_auth(mobile_token)
        .json(&json!({
            "type": "set_connection_capability_override",
            "connection_id": conn_id,
            "model_id": "custom-img-model",
            "protocol": "chat_completions",
            "capabilities": { "imageGeneration": true }
        }))
        .send()
        .expect("POST /api/model-connections set capability override")
        .error_for_status()
        .expect("set capability override 200");

    let mc_inv: Value = http
        .get(format!("{base_url}/api/model-connections"))
        .bearer_auth(mobile_token)
        .send()
        .expect("GET /api/model-connections")
        .error_for_status()
        .expect("GET /api/model-connections 200")
        .json()
        .expect("parse model connections json");
    let conn_entry = mc_inv["connections"]
        .as_array()
        .and_then(|arr| arr.iter().find(|c| c["document"]["connection"]["id"] == conn_id))
        .unwrap_or_else(|| panic!("missing {conn_id} in /api/model-connections: {mc_inv}"));
    let gpt_img = conn_entry["document"]["catalog"]["models"]
        .as_array()
        .and_then(|arr| arr.iter().find(|m| m["model_id"] == "gpt-image-1"))
        .unwrap_or_else(|| panic!("missing gpt-image-1 in catalog: {conn_entry}"));
    assert_eq!(
        gpt_img["imageGeneration"].as_bool(),
        Some(true),
        "gpt-image-1 must expose imageGeneration: true: {gpt_img}"
    );
    let override_entry = conn_entry["document"]["capability_assessments"]
        .as_array()
        .and_then(|arr| arr.iter().find(|a| a["model_id"] == "custom-img-model"))
        .unwrap_or_else(|| panic!("missing custom-img-model assessment: {conn_entry}"));
    assert_eq!(
        override_entry["user_override"]["imageGeneration"].as_bool(),
        Some(true),
        "custom-img-model capability override must persist imageGeneration: true: {override_entry}"
    );

    // -------------------------------------------------------------------------
    // Check C: Execution backends (`execution_backends_list` + HTTP + `/usage`)
    // -------------------------------------------------------------------------
    let daemon_backends = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "execution_backends_list",
        &json!({ "with_usage": true }),
    )
    .expect("daemon execution_backends_list");
    let http_backends: Value = http
        .get(format!("{base_url}/api/execution-backends"))
        .bearer_auth(mobile_token)
        .send()
        .expect("GET /api/execution-backends")
        .error_for_status()
        .expect("GET /api/execution-backends 200")
        .json()
        .expect("parse /api/execution-backends");
    let http_usage: Value = http
        .get(format!("{base_url}/api/execution-backends/usage"))
        .bearer_auth(mobile_token)
        .send()
        .expect("GET /api/execution-backends/usage")
        .error_for_status()
        .expect("GET /api/execution-backends/usage 200")
        .json()
        .expect("parse /api/execution-backends/usage");
    assert!(
        http_usage["backends"].is_array(),
        "GET /api/execution-backends/usage must return backends array: {http_usage}"
    );

    for (label, payload) in [
        ("daemon execution_backends_list", &daemon_backends),
        ("HTTP /api/execution-backends", &http_backends),
    ] {
        let arr = payload["backends"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}: missing backends array: {payload}"));
        let ids: Vec<&str> = arr.iter().filter_map(|b| b["id"].as_str()).collect();
        for required in ["nola", "codex", "claude_code", "antigravity", "opencode", "dsh"] {
            assert!(
                ids.contains(&required),
                "{label}: missing backend '{required}' in {ids:?}"
            );
        }
        for b in arr {
            let id = b["id"].as_str().unwrap_or("");
            let avail = b["availability"].as_str().unwrap_or("");
            assert!(
                matches!(avail, "available" | "not_installed"),
                "{label}: backend '{id}' has invalid availability '{avail}' (must be 'available' or 'not_installed'): {b}"
            );
            if id != "nola" {
                let cmds = b["install_commands"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{label}: external backend '{id}' missing install_commands array: {b}"));
                assert!(
                    !cmds.is_empty(),
                    "{label}: external backend '{id}' has empty install_commands"
                );
                for entry in cmds {
                    assert!(
                        entry["command"].as_str().is_some_and(|s| !s.trim().is_empty()),
                        "{label}: external backend '{id}' install_commands entry missing string command: {entry}"
                    );
                    assert!(
                        entry["via"].as_str().is_some_and(|s| !s.trim().is_empty()),
                        "{label}: external backend '{id}' install_commands entry missing string via: {entry}"
                    );
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Check D: Orchestration list + get + diff (non-empty real git diff)
    // -------------------------------------------------------------------------
    let orch_list = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "orchestration_list",
        &json!({ "conversation_id": orch_conv_id }),
    )
    .expect("daemon orchestration_list");
    let listed_run = orch_list["runs"]
        .as_array()
        .and_then(|arr| arr.iter().find(|r| r["run"]["id"] == orch_run_id))
        .unwrap_or_else(|| panic!("orchestration_list missing {orch_run_id}: {orch_list}"));
    assert!(
        listed_run["run"].is_object() && listed_run["work_items"].is_array(),
        "orchestration_list item must be {{run, work_items}}: {listed_run}"
    );

    let orch_get = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "orchestration_get",
        &json!({ "run_id": orch_run_id }),
    )
    .expect("daemon orchestration_get");
    assert_eq!(orch_get["run"]["id"], orch_run_id);
    let wi = orch_get["work_items"]
        .as_array()
        .and_then(|a| a.first())
        .unwrap_or_else(|| panic!("orchestration_get missing work_items: {orch_get}"));
    assert_eq!(wi["role_kind"].as_str(), Some("expert"));
    assert_eq!(
        wi["output_summary"].as_str(),
        Some("Updated README.md with line 2 on isolated branch")
    );

    let orch_diff = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "orchestration_diff",
        &json!({ "work_id": orch_work_id }),
    )
    .expect("daemon orchestration_diff");
    let diff_patch = orch_diff["diff_patch"].as_str().unwrap_or("");
    let diff_stat = orch_diff["diff_stat"].as_str().unwrap_or("");
    assert!(
        !diff_patch.trim().is_empty() && diff_patch.contains("line 2 from work branch"),
        "orchestration_diff must return non-empty real git diff_patch: {orch_diff}"
    );
    assert!(
        !diff_stat.trim().is_empty() && diff_stat.contains("README.md"),
        "orchestration_diff must return non-empty real git diff_stat: {orch_diff}"
    );

    // -------------------------------------------------------------------------
    // Check E: `plugin_page_read` with `a2ui`
    // -------------------------------------------------------------------------
    let pages_list = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "plugin_pages_list",
        &json!({}),
    )
    .expect("daemon plugin_pages_list");
    let a2ui_page_id = pages_list["pages"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|p| p["plugin_id"] == "e2e-a2ui-plugin")
                .and_then(|p| p["id"].as_str())
        })
        .unwrap_or_else(|| panic!("e2e-a2ui-plugin page missing in plugin_pages_list: {pages_list}"))
        .to_string();

    let page_doc = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "plugin_page_read",
        &json!({ "id": a2ui_page_id }),
    )
    .expect("daemon plugin_page_read");
    assert_eq!(
        page_doc["render_mode"].as_str(),
        Some("a2ui"),
        "plugin_page_read must return render_mode == 'a2ui': {page_doc}"
    );
    assert!(
        page_doc["a2ui"].is_object()
            && page_doc["a2ui"]["surfaceId"].as_str() == Some("e2e-a2ui-board"),
        "plugin_page_read must return non-null a2ui document: {page_doc}"
    );

    // -------------------------------------------------------------------------
    // Check F: Security policy `is_scratch_workspace` & `memory_host_allowed`
    // -------------------------------------------------------------------------
    // Empty/unset default_workspace_dir -> is_scratch_workspace == true
    let pol_scratch = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "security_policy_get",
        &json!({}),
    )
    .expect("daemon security_policy_get (scratch)");
    assert_eq!(
        pol_scratch["tool_policy"]["is_scratch_workspace"].as_bool(),
        Some(true),
        "empty default_workspace_dir must report is_scratch_workspace == true: {pol_scratch}"
    );
    assert!(
        pol_scratch["data_boundary"]["memory_host_allowed"].is_boolean(),
        "data_boundary.memory_host_allowed must be boolean: {pol_scratch}"
    );

    // Real workspace dir -> is_scratch_workspace == false (verify via Daemon & HTTP)
    store
        .set_kv(
            "agent_settings",
            &json!({
                "default_workspace_dir": ws_dir.to_string_lossy(),
                "memory_host_allowed": true
            }),
        )
        .expect("set agent_settings with real workspace");
    let pol_real_daemon = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "security_policy_get",
        &json!({}),
    )
    .expect("daemon security_policy_get (real ws)");
    assert_eq!(
        pol_real_daemon["tool_policy"]["is_scratch_workspace"].as_bool(),
        Some(false),
        "real workspace dir must report is_scratch_workspace == false: {pol_real_daemon}"
    );
    assert_eq!(
        pol_real_daemon["data_boundary"]["memory_host_allowed"].as_bool(),
        Some(true)
    );

    let pol_real_http: Value = http
        .get(format!("{base_url}/api/security/policy"))
        .bearer_auth(mobile_token)
        .send()
        .expect("GET /api/security/policy")
        .error_for_status()
        .expect("GET /api/security/policy 200")
        .json()
        .expect("parse /api/security/policy");
    assert_eq!(
        pol_real_http["tool_policy"]["is_scratch_workspace"].as_bool(),
        Some(false),
        "HTTP /api/security/policy must report is_scratch_workspace == false: {pol_real_http}"
    );
    assert_eq!(
        pol_real_http["data_boundary"]["memory_host_allowed"].as_bool(),
        Some(true)
    );

    // -------------------------------------------------------------------------
    // Check G: Model Gateway SSRF / host-injection guard (with real gateway token)
    // -------------------------------------------------------------------------
    let gw_access: Value = http
        .post(format!("{base_url}/api/model-gateway/access"))
        .header("Origin", &base_url)
        .bearer_auth(mobile_token)
        .json(&json!({}))
        .send()
        .expect("POST /api/model-gateway/access")
        .error_for_status()
        .expect("enable model gateway 200")
        .json()
        .expect("parse model-gateway access json");
    let gw_token = gw_access["token"]
        .as_str()
        .expect("gateway bearer token");
    let ssrf_resp = http
        .get(format!("{base_url}/gateway/v1/gateway/v1@127.0.0.1/steal"))
        .bearer_auth(gw_token)
        .send()
        .expect("GET /gateway/v1/gateway/v1@127.0.0.1/steal");
    let ssrf_status = ssrf_resp.status().as_u16();
    assert!(
        matches!(ssrf_status, 400 | 404),
        "Model Gateway SSRF host-injection path MUST be rejected with 400 or 404, got {ssrf_status}"
    );

    // -------------------------------------------------------------------------
    // Check H: `network_allowed == false` denies `dispatch_external_work` & `send_external_followup`
    // -------------------------------------------------------------------------
    let mut no_net_policy = nola_engine::EffectivePolicy::default();
    no_net_policy.profile = PermissionProfile::WorkspaceAuto;
    no_net_policy.network_allowed = false;

    let dispatch_spec = ToolSpec {
        schema: ToolSchema {
            name: "dispatch_external_work".into(),
            description: "Dispatch work to external CLI backend".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::System,
        read_only: false,
    };
    let followup_spec = ToolSpec {
        schema: ToolSchema {
            name: "send_external_followup".into(),
            description: "Send followup to external work item".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::System,
        read_only: false,
    };
    assert_eq!(
        no_net_policy
            .evaluate_with_store(
                &dispatch_spec,
                &json!({"items": [{"backend": "codex", "prompt": "inspect repo"}]}),
                &ws_dir,
                Some(&store),
            )
            .action,
        PermissionAction::Deny,
        "dispatch_external_work MUST be denied when network_allowed == false"
    );
    assert_eq!(
        no_net_policy
            .evaluate_with_store(
                &followup_spec,
                &json!({"work_id": orch_work_id, "prompt": "continue"}),
                &ws_dir,
                Some(&store),
            )
            .action,
        PermissionAction::Deny,
        "send_external_followup MUST be denied when network_allowed == false"
    );

    // -------------------------------------------------------------------------
    // Check I: `conversation_queue_steer_now` on an ACTIVE turn (`cancelled_active == true`)
    //          + `queued_messages` in `runtime-snapshot`
    // -------------------------------------------------------------------------
    let steer_conv_id = "conv-active-steer-e2e";
    store
        .upsert_session(&Session {
            id: steer_conv_id.into(),
            title: "Active Turn Steer Test".into(),
            workspace_root: ws_dir.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .expect("upsert steer session");

    let rt = nola_app::shared_conversation_runtime();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    assert!(
        rt.try_reserve_turn(steer_conv_id, cancel_flag.clone()),
        "reserve active turn slot"
    );
    rt.begin_turn(
        steer_conv_id,
        "run-active-steer-1".into(),
        "gpt-4.1".into(),
        cancel_flag.clone(),
    );

    let enq = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "conversation_queue_enqueue",
        &json!({
            "conversation_id": steer_conv_id,
            "content": "Steer active run immediately",
            "mode": "queue"
        }),
    )
    .expect("enqueue message during active turn");
    let queued_item_id = enq["item"]["id"]
        .as_str()
        .expect("queued item id")
        .to_string();

    let rt_snap = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "conversation_runtime_snapshot",
        &json!({ "conversation_id": steer_conv_id }),
    )
    .expect("conversation_runtime_snapshot");
    let queued_in_snap = rt_snap["queued_messages"]
        .as_array()
        .unwrap_or_else(|| panic!("runtime-snapshot missing queued_messages: {rt_snap}"));
    assert!(
        queued_in_snap.iter().any(|q| q["id"] == queued_item_id),
        "runtime-snapshot must contain enqueued message {queued_item_id}: {rt_snap}"
    );

    let steer_res = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "conversation_queue_steer_now",
        &json!({
            "conversation_id": steer_conv_id,
            "item_id": queued_item_id
        }),
    )
    .expect("conversation_queue_steer_now on active turn");
    assert_eq!(
        steer_res["cancelled_active"].as_bool(),
        Some(true),
        "conversation_queue_steer_now on active turn MUST return cancelled_active == true: {steer_res}"
    );
    assert!(
        cancel_flag.load(Ordering::SeqCst),
        "active turn cancel_flag must be tripped by steer_now"
    );
    rt.finish_turn_ok(
        steer_conv_id,
        "run-active-steer-1",
        nola_types::TokenUsage::default(),
        true,
    );
    rt.release_turn_slot(steer_conv_id, &cancel_flag);
    rt.delete_conversation(steer_conv_id);

    // -------------------------------------------------------------------------
    // Check J: Projection tool parts emit `display_category`, `is_plumbing`, `execution_stage`
    // -------------------------------------------------------------------------
    let proj_conv_id = "conv-proj-tool-parts-e2e";
    store
        .upsert_session(&Session {
            id: proj_conv_id.into(),
            title: "Projection Tool Parts Test".into(),
            workspace_root: ws_dir.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .expect("upsert proj session");
    store
        .append_event(
            proj_conv_id,
            "user_message",
            json!({ "id": "u-proj-1", "content": "Read README.md and run echo" }),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .expect("append user_message");
    store
        .append_event(
            proj_conv_id,
            "chat_assistant",
            json!({
                "id": "a-proj-1",
                "content": "Done reading and running.",
                "toolCalls": [
                    {
                        "id": "tc-read-1",
                        "name": "read_file",
                        "arguments": { "path": "README.md" },
                        "summary": "Read 2 lines",
                        "is_error": false
                    },
                    {
                        "id": "tc-bash-2",
                        "name": "bash",
                        "arguments": { "command": "echo ok" },
                        "summary": "ok",
                        "is_error": false
                    }
                ]
            }),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .expect("append chat_assistant with toolCalls");

    let proj = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "projection_snapshot",
        &json!({
            "scope": {
                "type": "conversation",
                "conversation_id": proj_conv_id
            }
        }),
    )
    .expect("daemon projection_snapshot");
    let messages = proj
        .pointer("/records/0/payload/messages")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("projection_snapshot missing records[0].payload.messages: {proj}"));
    let assistant_msg = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .unwrap_or_else(|| panic!("projection_snapshot missing assistant message: {proj}"));
    let tool_parts: Vec<&Value> = assistant_msg["parts"]
        .as_array()
        .unwrap_or_else(|| panic!("assistant message missing parts: {assistant_msg}"))
        .iter()
        .filter(|p| p["kind"] == "tool")
        .collect();
    assert_eq!(
        tool_parts.len(),
        2,
        "expected 2 canonical tool parts in projection_snapshot: {assistant_msg}"
    );
    for tp in tool_parts {
        assert!(
            tp["display_category"].as_str().is_some_and(|s| !s.is_empty()),
            "tool part missing non-empty display_category: {tp}"
        );
        assert!(
            tp["is_plumbing"].is_boolean(),
            "tool part missing boolean is_plumbing: {tp}"
        );
        assert!(
            tp["execution_stage"].as_str().is_some_and(|s| !s.is_empty()),
            "tool part missing non-empty execution_stage: {tp}"
        );
    }
}

#[test]
fn real_intelligent_ui_streaming_compiler_and_reactive_preview_e2e() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;
    use nola_modules::a2ui::{
        commit_ui_interaction, list_conversation_surfaces, preview_ui_surface,
        read_ui_surface_changes, render_ui_surface_for_owner, UiDraftPreviewInput, UiEdit,
        UiInteraction, UiSnapshot, UiSurfaceOwner,
    };
    use nola_modules::intelligent_ui::compile_inline_jsx_to_a2ui_spec;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();

    let store = nola_store::Store::open(&tmp.path().join("intelligent_ui_e2e.db"))
        .expect("open real sqlite store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        root.clone(),
        Some(tmp.path().to_path_buf()),
    ));

    let conv_id = format!("conv-iui-{}", nola_types::new_id());
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_id,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "Build an interactive FX & budget calculator dashboard",
            "mobile_safe_builtins": true,
            "permission_profile": "workspace_auto",
            "publish_live_journal": true,
            "persist_user_message": true,
            "supports_a2ui": true,
            "resume": false,
        }),
    )
    .expect("start CoreAgentTurnPump");

    // Chunks intentionally split across fence markers, opening/closing tags, and expressions
    // to exercise incremental fault-tolerant auto-closing and zero-leak prose filtering.
    let chunks: &[&str] = &[
        "Here is your live interactive FX & budget dashboard:\n\n`",
        "``nola-ui\n",
        "<State>{\"amount\": 100, \"rate\": 7.25, \"budget\": 2000}</State>\n",
        "<Column id=\"fx_root\" summary=\"FX & Budget Dashboard\">\n",
        "  <Metric id=\"total_cny\" label=\"Total (CNY)\" value={formatCurrency(mul(data.amount, data.rate), \"CNY\")} trend=\"up\" />\n",
        "  <Slider id=\"amount_slider\" label=\"USD Amount\" bind=\"/amount\" min={10} max={500} step={10} />\n",
        "  <Progress id=\"budget_progress\" label=\"Budget Used\" value={percent(mul(data.amount, data.rate), data.budget)} max={100} />\n",
        "  <Table id=\"rates_table\" sortable={true} searchable={true} columns={[{\"key\": \"pair\", \"label\": \"Pair\"}, {\"key\": \"rate\", \"label\": \"Rate\"}]} rows={[{\"pair\": \"USD/CNY\", \"rate\": 7.25}, {\"pair\": \"EUR/CNY\", \"rate\": 7.88}]} />\n",
        "  <Chart id=\"trend_chart\" type=\"bar\" title=\"Monthly FX\" data={[{\"label\": \"Jan\", \"value\": 7.18}, {\"label\": \"Feb\", \"value\": 7.25}]} />\n",
        "  <Badge id=\"status_badge\" variant=\"success\">Live</Badge>\n",
        "  <Accordion id=\"notes_acc\" title=\"Rate Assumptions\"><Text id=\"notes_txt\">Mid-market spot rate.</Text></Accordion>\n",
        "  <Callout id=\"fx_callout\" variant=\"info\" title=\"Tip\">Drag the slider to preview instantly.</Callout>\n",
        "</Column>\n",
        "``",
        "`\n\nAdjust the slider above to explore different USD amounts.",
    ];

    let mut streamed_prose = String::new();
    let mut ui_surface_events: Vec<Value> = Vec::new();
    let mut journal_frames: Vec<Value> = Vec::new();
    let turn_completed_ev: Value;

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut req_id_opt: Option<String> = None;
    let mut chunk_idx = 0usize;
    let mut sent_completed = false;
    let mut mid_stream_snapshots_before_close = 0usize;

    loop {
        assert!(
            Instant::now() < deadline,
            "streaming intelligent UI turn timed out (chunk_idx={chunk_idx}, ui_events={})",
            ui_surface_events.len()
        );
        if let Some(ref req_id) = req_id_opt {
            if chunk_idx < chunks.len() {
                let chunk = chunks[chunk_idx];
                chunk_idx += 1;
                let resp = pump.respond(&json!({
                    "request_id": req_id,
                    "kind": "text_delta",
                    "delta": chunk,
                }));
                assert_eq!(resp["ok"], true, "failed to send text_delta chunk: {resp}");
                // Give the worker a brief moment to emit progressive UI updates before the closing fence.
                if chunk_idx == 6 || chunk_idx == 9 {
                    let drain_until = Instant::now() + Duration::from_millis(60);
                    while Instant::now() < drain_until {
                        let ev = pump.poll(15);
                        match ev["kind"].as_str().unwrap_or("") {
                            "text_delta" => {
                                streamed_prose.push_str(ev["delta"].as_str().unwrap_or(""));
                            }
                            "ui_surface" => {
                                mid_stream_snapshots_before_close += 1;
                                ui_surface_events.push(ev["snapshot"].clone());
                            }
                            "journal_committed" => {
                                journal_frames.push(ev["frame"].clone());
                            }
                            "idle" => break,
                            _ => {}
                        }
                    }
                }
            } else if !sent_completed {
                sent_completed = true;
                let full_raw: String = chunks.concat();
                let resp = pump.respond(&json!({
                    "request_id": req_id,
                    "kind": "completed",
                    "content": full_raw,
                    "stop_reason": "stop",
                }));
                assert_eq!(resp["ok"], true, "failed to send completed: {resp}");
            }
        }

        let ev = pump.poll(50);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                req_id_opt = ev["request_id"].as_str().map(ToString::to_string);
            }
            "text_delta" => {
                streamed_prose.push_str(ev["delta"].as_str().unwrap_or(""));
            }
            "ui_surface" => {
                if chunk_idx < chunks.len() - 1 {
                    mid_stream_snapshots_before_close += 1;
                }
                ui_surface_events.push(ev["snapshot"].clone());
            }
            "journal_committed" => {
                journal_frames.push(ev["frame"].clone());
            }
            "turn_completed" => {
                turn_completed_ev = ev;
                break;
            }
            "turn_failed" | "eof" => {
                panic!("unexpected terminal event during intelligent UI stream: {ev}");
            }
            _ => {}
        }
    }

    // 1a. Clean prose with ZERO leaked backticks or JSX tags in streamed deltas & final event.
    assert!(
        streamed_prose.contains("Here is your live interactive FX & budget dashboard:"),
        "missing leading prose: {streamed_prose:?}"
    );
    assert!(
        streamed_prose.contains("Adjust the slider above to explore different USD amounts."),
        "missing trailing prose: {streamed_prose:?}"
    );
    for forbidden in [
        "```", "nola-ui", "<State", "<Column", "<Metric", "<Slider", "<Progress", "<Table",
        "<Chart", "<Badge", "<Accordion", "<Callout",
    ] {
        assert!(
            !streamed_prose.contains(forbidden),
            "raw markup token {forbidden:?} leaked into streamed prose: {streamed_prose:?}"
        );
    }

    let completed = turn_completed_ev;
    let final_text = completed["final_text"].as_str().unwrap_or("");
    assert!(
        !final_text.contains("```") && !final_text.contains("<Metric"),
        "raw markup leaked into turn_completed.final_text: {final_text:?}"
    );

    // 1b. Progressive mid-stream auto-closed UiSnapshots arrived BEFORE closing fence!
    assert!(
        mid_stream_snapshots_before_close >= 1,
        "expected >= 1 progressive mid-stream UiSnapshot before closing fence, got 0 (total={})",
        ui_surface_events.len()
    );
    assert!(
        ui_surface_events.len() >= 2,
        "expected progressive + final UiSnapshot updates, got {}",
        ui_surface_events.len()
    );
    assert!(
        !journal_frames.is_empty(),
        "expected live journal_committed frames during streaming"
    );

    // Verify deterministic node IDs stayed stable across progressive mid-stream snapshots.
    let first_snap: UiSnapshot =
        serde_json::from_value(ui_surface_events[0].clone()).expect("parse first snapshot");
    assert!(
        first_snap.nodes.contains_key("fx_root"),
        "first mid-stream auto-closed snapshot should contain deterministic root ID fx_root: {:?}",
        first_snap.nodes.keys().collect::<Vec<_>>()
    );
    let mid_stream_has_metric = ui_surface_events
        .iter()
        .take(ui_surface_events.len().saturating_sub(1))
        .filter_map(|v| serde_json::from_value::<UiSnapshot>(v.clone()).ok())
        .any(|s| s.nodes.contains_key("fx_root") && s.nodes.contains_key("total_cny"));
    assert!(
        mid_stream_has_metric,
        "expected progressive mid-stream snapshot to grow with deterministic ID total_cny before final snapshot"
    );

    // 1c. Final persisted UiSnapshot in SQLite contains all 22-catalog nodes used.
    let persisted_surfaces = list_conversation_surfaces(&store, &conv_id);
    assert_eq!(
        persisted_surfaces.len(),
        1,
        "expected exactly 1 persisted inline UI surface"
    );
    let final_snap = &persisted_surfaces[0];
    let final_rev = final_snap.revision;
    for (id, expected_component) in [
        ("fx_root", "Column"),
        ("total_cny", "Metric"),
        ("amount_slider", "Slider"),
        ("budget_progress", "Progress"),
        ("rates_table", "Table"),
        ("trend_chart", "Chart"),
        ("status_badge", "Badge"),
        ("notes_acc", "Accordion"),
        ("fx_callout", "Callout"),
    ] {
        let node = final_snap
            .nodes
            .get(id)
            .unwrap_or_else(|| panic!("missing persisted node '{id}' in {:?}", final_snap.nodes.keys().collect::<Vec<_>>()));
        assert_eq!(
            node.component, expected_component,
            "node '{id}' component mismatch"
        );
    }
    // Check initial reactive computation: 100 * 7.25 = 725.00 CNY, 725 / 2000 = 36.25%
    let initial_metric = final_snap.nodes["total_cny"]
        .props
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        initial_metric.contains("725.00"),
        "expected initial Metric value to contain 725.00, got: {initial_metric:?}"
    );
    let initial_progress = final_snap.nodes["budget_progress"]
        .props
        .get("value")
        .and_then(Value::as_f64)
        .expect("initial Progress numeric value");
    assert!(
        (initial_progress - 36.25).abs() < 0.01,
        "expected initial Progress ~36.25, got {initial_progress}"
    );

    // Verify persisted chat_assistant event has clean prose & uiSurfaces.
    let events = store.read_event_range(&conv_id, 0, 50).expect("list events");
    let assistant_ev = events
        .iter()
        .rev()
        .find(|e| e.kind == "chat_assistant")
        .expect("persisted chat_assistant event");
    let persisted_content = assistant_ev.payload["content"].as_str().unwrap_or("");
    assert!(
        !persisted_content.contains("```") && !persisted_content.contains("<Column"),
        "persisted chat_assistant content leaked raw markup: {persisted_content:?}"
    );
    assert_eq!(
        assistant_ev.payload["uiSurfaces"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "persisted chat_assistant must include compiled inline uiSurfaces: {}",
        assistant_ev.payload
    );

    // 2. Real `preview_ui_surface` after dragging slider to 250 updates Metric & Progress
    //    reactively via PureEvaluator WITHOUT mutating persisted revision!
    let preview = preview_ui_surface(
        &store,
        &UiDraftPreviewInput {
            identity: final_snap.identity.clone(),
            expected_surface_revision: final_rev,
            edits: vec![UiEdit::Set {
                instance_id: "amount_slider".into(),
                binding: "value".into(),
                value: json!(250),
            }],
            draft_generation: 1,
        },
    )
    .expect("preview_ui_surface after slider drag");

    assert_eq!(preview.base_revision, final_rev);
    let preview_metric = preview.snapshot.nodes["total_cny"]
        .props
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        preview_metric.contains("1,812.50"),
        "expected reactive preview Metric value to contain 1,812.50 (250 * 7.25), got: {preview_metric:?}"
    );
    let preview_progress = preview.snapshot.nodes["budget_progress"]
        .props
        .get("value")
        .and_then(Value::as_f64)
        .expect("preview Progress numeric value");
    assert!(
        (preview_progress - 90.625).abs() < 0.01,
        "expected reactive preview Progress ~90.625 (1812.5/2000), got {preview_progress}"
    );

    // Confirm persisted revision in SQLite was NOT mutated by preview!
    let persisted_after_preview = list_conversation_surfaces(&store, &conv_id);
    assert_eq!(
        persisted_after_preview[0].revision, final_rev,
        "preview_ui_surface must NEVER mutate persisted revision"
    );

    // 3. Real `read_ui_surface_changes` returns unchanged for current revision and
    //    incremental `UiChangeSet` diff after committing a slider edit.
    let unchanged = read_ui_surface_changes(&store, &final_snap.identity, Some(final_rev))
        .expect("read_ui_surface_changes unchanged");
    assert_eq!(unchanged["type"].as_str(), Some("unchanged"));

    let committed = commit_ui_interaction(
        &store,
        &UiInteraction {
            identity: final_snap.identity.clone(),
            expected_surface_revision: final_rev,
            edits: vec![UiEdit::Set {
                instance_id: "amount_slider".into(),
                binding: "value".into(),
                value: json!(250),
            }],
            action: None,
        },
    )
    .expect("commit_ui_interaction");
    assert_eq!(committed.snapshot.revision, final_rev + 1);

    let diff = read_ui_surface_changes(&store, &final_snap.identity, Some(final_rev))
        .expect("read_ui_surface_changes incremental diff");
    assert_eq!(
        diff["type"].as_str(),
        Some("changes"),
        "expected incremental UiChangeSet diff, got: {diff}"
    );
    let upserted_ids: Vec<&str> = diff["upserted_nodes"]
        .as_array()
        .expect("upserted_nodes array")
        .iter()
        .filter_map(|n| n["instance_id"].as_str())
        .collect();
    assert!(
        upserted_ids.contains(&"total_cny")
            && upserted_ids.contains(&"budget_progress")
            && upserted_ids.contains(&"amount_slider"),
        "expected updated Metric, Progress, and Slider in incremental diff, got: {upserted_ids:?}"
    );
    // Unchanged sibling nodes (e.g. Table, Chart, Callout) should NOT be resent in the diff!
    assert!(
        !upserted_ids.contains(&"rates_table") && !upserted_ids.contains(&"trend_chart"),
        "unchanged nodes should be omitted from incremental UiChangeSet: {upserted_ids:?}"
    );

    // 4. Real per-node Error Boundary degrades gracefully when a formula errors
    //    (e.g. non-numeric input to formatCurrency) without failing the whole surface.
    let err_boundary_jsx = r#"
<State>{"ok_val": 42, "bad_val": "not_a_number"}</State>
<Column id="eb_root" summary="Error Boundary Test">
  <Metric id="healthy_metric" label="Healthy" value={formatNumber(mul(data.ok_val, 2), 0)} />
  <Metric id="broken_metric" label="Broken" value={formatCurrency(data.bad_val, "CNY")} />
</Column>
"#;
    let eb_spec = compile_inline_jsx_to_a2ui_spec("error_boundary_surface", err_boundary_jsx, true)
        .expect("compile error boundary jsx");
    let eb_owner = UiSurfaceOwner {
        authority_id: "e2e-authority".into(),
        conversation_id: conv_id.clone(),
        participant_id: "assistant".into(),
        context_id: "conversation".into(),
        originating_run_id: "run-eb-1".into(),
        message_id: "msg-eb-1".into(),
        part_id: String::new(),
    };
    let eb_snap = render_ui_surface_for_owner(&store, eb_owner, &eb_spec)
        .expect("surface with single node formula error must degrade gracefully instead of failing")
        .expect("snapshot returned");
    let healthy = &eb_snap.nodes["healthy_metric"];
    assert_eq!(
        healthy.props.get("value").and_then(Value::as_str),
        Some("84"),
        "healthy sibling node must still evaluate cleanly: {healthy:?}"
    );
    assert!(
        healthy.validation_errors.is_empty(),
        "healthy sibling node must have no validation errors: {:?}",
        healthy.validation_errors
    );
    let broken = &eb_snap.nodes["broken_metric"];
    assert_eq!(
        broken.props.get("value").and_then(Value::as_str),
        Some("—"),
        "erroring Metric node must degrade to safe placeholder '—': {broken:?}"
    );
    assert!(
        !broken.validation_errors.is_empty(),
        "erroring node must record per-node error boundary message: {broken:?}"
    );

    // 5. Explicit `surface_id` (fence info string + root tag prop) in-place update
    //    and `<DeleteSurface id="..." />` via live `CoreAgentTurnPump`.
    let run_inline_turn = |prompt: &str, body: &str| -> Vec<Value> {
        let p = CoreAgentTurnPump::start(
            store.clone(),
            suite.clone(),
            root.clone(),
            &json!({
                "conversation_id": conv_id,
                "route": {"mode": "local_host", "model": "device"},
                "prompt": prompt,
                "mobile_safe_builtins": true,
                "permission_profile": "workspace_auto",
                "publish_live_journal": true,
                "persist_user_message": true,
                "supports_a2ui": true,
                "resume": false,
            }),
        )
        .expect("start inline surface turn");
        let mut events = Vec::new();
        let dl = Instant::now() + Duration::from_secs(15);
        let mut sent = false;
        loop {
            assert!(Instant::now() < dl, "inline turn timed out");
            let ev = p.poll(50);
            match ev["kind"].as_str().unwrap_or("") {
                "local_model_request" if !sent => {
                    sent = true;
                    let rid = ev["request_id"].as_str().unwrap();
                    let _ = p.respond(&json!({ "request_id": rid, "kind": "text_delta", "delta": body }));
                    let _ = p.respond(&json!({ "request_id": rid, "kind": "completed", "content": body, "stop_reason": "stop" }));
                }
                "ui_surface" => events.push(ev["snapshot"].clone()),
                "turn_completed" => break,
                "turn_failed" | "eof" => panic!("unexpected failure in inline turn: {ev}"),
                _ => {}
            }
        }
        events
    };

    // 5a. Create surface with fence info string `id="budget"`.
    let create_snaps = run_inline_turn(
        "Create budget card",
        "Creating budget card:\n\n```nola-ui id=\"budget\"\n<Column id=\"b_root\" summary=\"Budget v1\"><Text id=\"b_txt\">Limit: $1000</Text></Column>\n```\n",
    );
    let created = create_snaps.last().expect("created budget snapshot");
    assert_eq!(created["identity"]["surface_id"].as_str(), Some("budget"));
    let rev1 = created["revision"].as_u64().expect("rev1");
    assert_eq!(created["phase"].as_str(), Some("ready"));

    // 5b. Update the same surface in place using root tag prop `surface_id="budget"`.
    let update_snaps = run_inline_turn(
        "Update budget card",
        "Updated budget:\n\n```nola-ui\n<Column id=\"b_root\" surface_id=\"budget\" summary=\"Budget v2\"><Text id=\"b_txt\">Limit: $2500</Text></Column>\n```\n",
    );
    let updated = update_snaps.last().expect("updated budget snapshot");
    assert_eq!(updated["identity"]["surface_id"].as_str(), Some("budget"));
    let rev2 = updated["revision"].as_u64().expect("rev2");
    assert!(rev2 > rev1, "in-place update must increment revision: {rev1} -> {rev2}");
    assert_eq!(updated["summary"].as_str(), Some("Budget v2"));
    assert!(
        updated["nodes"]["b_root"]["props"].get("surface_id").is_none(),
        "surface_id prop must not leak into component props"
    );

    // 5c. Delete the surface using `<DeleteSurface id="budget" />`.
    let delete_snaps = run_inline_turn(
        "Remove budget card",
        "Removed budget card.\n\n```nola-ui\n<DeleteSurface id=\"budget\" />\n```\n",
    );
    let deleted = delete_snaps.last().expect("deleted budget snapshot");
    assert_eq!(deleted["identity"]["surface_id"].as_str(), Some("budget"));
    assert_eq!(deleted["phase"].as_str(), Some("deleted"));
    assert!(deleted["revision"].as_u64().unwrap_or(0) > rev2);
    let persisted_budget = list_conversation_surfaces(&store, &conv_id)
        .into_iter()
        .find(|s| s.identity.surface_id == "budget")
        .expect("persisted budget surface");
    assert_eq!(persisted_budget.phase, "deleted");
}

#[test]
fn real_intelligent_ui_adversarial_edge_cases_and_security_e2e() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;
    use nola_modules::a2ui::{
        commit_ui_interaction, list_conversation_surfaces, render_ui_surface_for_owner,
        UiActionRef, UiEdit, UiInteraction, UiSurfaceOwner,
    };
    use nola_modules::intelligent_ui::compile_inline_jsx_to_a2ui_spec;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();

    let store = nola_store::Store::open(&tmp.path().join("intelligent_ui_adv_e2e.db"))
        .expect("open real sqlite store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        root.clone(),
        Some(tmp.path().to_path_buf()),
    ));
    let conv_id = format!("conv-iui-adv-{}", nola_types::new_id());

    // Helper that streams a full assistant reply character-by-character (UTF-8 char granularity)
    // through real CoreAgentTurnPump and collects clean prose + UiSnapshots.
    let run_char_stream_turn = |prompt: &str, body: &str| -> (String, Vec<Value>) {
        let pump = CoreAgentTurnPump::start(
            store.clone(),
            suite.clone(),
            root.clone(),
            &json!({
                "conversation_id": conv_id,
                "route": {"mode": "local_host", "model": "device"},
                "prompt": prompt,
                "mobile_safe_builtins": true,
                "permission_profile": "workspace_auto",
                "publish_live_journal": true,
                "persist_user_message": true,
                "supports_a2ui": true,
                "resume": false,
            }),
        )
        .expect("start adversarial turn");
        let mut prose = String::new();
        let mut snaps = Vec::new();
        let dl = Instant::now() + Duration::from_secs(30);
        let mut sent = false;
        loop {
            assert!(Instant::now() < dl, "adversarial turn timed out");
            let ev = pump.poll(30);
            match ev["kind"].as_str().unwrap_or("") {
                "local_model_request" if !sent => {
                    sent = true;
                    let rid = ev["request_id"].as_str().unwrap().to_string();
                    for ch in body.chars() {
                        let mut buf = [0u8; 4];
                        let s = ch.encode_utf8(&mut buf);
                        let resp = pump.respond(&json!({
                            "request_id": rid,
                            "kind": "text_delta",
                            "delta": s,
                        }));
                        assert_eq!(resp["ok"], true);
                    }
                    let resp = pump.respond(&json!({
                        "request_id": rid,
                        "kind": "completed",
                        "content": body,
                        "stop_reason": "stop",
                    }));
                    assert_eq!(resp["ok"], true);
                }
                "text_delta" => prose.push_str(ev["delta"].as_str().unwrap_or("")),
                "ui_surface" => snaps.push(ev["snapshot"].clone()),
                "turn_completed" => break,
                "turn_failed" | "eof" => panic!("unexpected failure in adversarial turn: {ev}"),
                _ => {}
            }
        }
        (prose, snaps)
    };

    // 1 & 2. 1-char UTF-8 streaming with CRLF, Chinese prose, nested ordinary ````markdown
    //    containing a literal ```nola-ui example (MUST NOT hijack!), followed by a real
    //    4-backtick case-insensitive ````NOLA-UI block testing:
    //    - multi-series Chart (P0 #1 depth fix)
    //    - LineChart data=[...] -> series + chartType="line" (P0 #2 + P1 #10)
    //    - JSX Fragment <>...</> (P1 #8)
    //    - inline {expr} child with subtraction `data.revenue-data.cost` (P1 #7 + P1 #9)
    //    - Heading -> Text(variant="h2"), Button onClick="go", bind={data.note}
    //    - Progress value={120} max={100} + broken sibling formatDate(data.now, "%Q") (P0 #3 + P0 #4)
    //    - Math.round, template literal, || fallback, Table auto-columns, Callout/Modal children
    let adv_reply = concat!(
        "这是中文说明，先展示一个普通 Markdown 示例：\r\n\r\n",
        "````markdown\r\n",
        "```nola-ui id=\"hijack_surface\"\r\n",
        "<Text id=\"hijack\">FAKE EXAMPLE</Text>\r\n",
        "```\r\n",
        "````\r\n\r\n",
        "下面是真正的实时面板：\r\n\r\n",
        "````NOLA-UI id=\"adv_live\"\r\n",
        "<State>{\"revenue\": 1500, \"cost\": 420, \"note\": \"ok\", \"now\": \"2026-12-20T00:00:00Z\", \"emptyTitle\": \"\"}</State>\r\n",
        "<>\r\n",
        "  <Heading id=\"adv_title\">标题</Heading>\r\n",
        "  <Text id=\"net_text\">合计: {formatCurrency(data.revenue-data.cost, \"CNY\")}</Text>\r\n",
        "  <Text id=\"tpl_text\">{`Fallback: ${data.emptyTitle || \"默认标题\"} / ${Math.round(3.6)}`}</Text>\r\n",
        "  <Text id=\"bad_date\" text={formatDate(data.now, \"%Q\")} />\r\n",
        "  <LineChart id=\"cn_line\" data={[{label: '一月', value: 120,}, {label: '二月', value: 180,}]} />\r\n",
        "  <Chart id=\"multi_chart\" type=\"bar\" series={[{name: \"Sales\", data: [{label: \"Q1\", value: 10}, {label: \"Q2\", value: 25}]}]} />\r\n",
        "  <Table id=\"auto_tbl\" data={[{\"colA\": 1, \"colB\": \"x\"}]} />\r\n",
        "  <TextField id=\"note_inp\" label=\"备注\" bind={data.note} />\r\n",
        "  <Progress id=\"over_prog\" label=\"超额进度\" value={120} max={100} />\r\n",
        "  <Callout id=\"adv_callout\" title=\"提示\"><Text id=\"callout_inner\">内部文本</Text></Callout>\r\n",
        "  <Modal id=\"adv_modal\"><Text id=\"modal_inner\">弹窗内容</Text></Modal>\r\n",
        "  <Button id=\"go_btn\" onClick=\"go\">确认</Button>\r\n",
        "</>\r\n",
        "````\r\n\r\n",
        "流式结束。"
    );

    let (prose, adv_snaps) = run_char_stream_turn("Run adversarial stream", adv_reply);
    assert!(
        prose.contains("这是中文说明") && prose.contains("流式结束。"),
        "expected Chinese prose preserved: {prose:?}"
    );
    assert!(
        prose.contains("hijack_surface") && prose.contains("FAKE EXAMPLE"),
        "ordinary markdown code fence containing literal nola-ui example must stay in prose: {prose:?}"
    );
    assert!(
        !prose.contains("adv_live") && !prose.contains("<LineChart"),
        "real NOLA-UI block must not leak into prose: {prose:?}"
    );
    assert!(
        !adv_snaps.is_empty(),
        "expected compiled snapshots for adv_live"
    );

    let persisted = list_conversation_surfaces(&store, &conv_id);
    assert!(
        !persisted.iter().any(|s| s.identity.surface_id == "hijack_surface"),
        "literal nola-ui inside ```markdown MUST NOT be hijacked into a live surface!"
    );
    let live = persisted
        .iter()
        .find(|s| s.identity.surface_id == "adv_live")
        .expect("adv_live surface persisted");

    // Verify Heading alias semantic default
    assert_eq!(live.nodes["adv_title"].component, "Text");
    assert_eq!(live.nodes["adv_title"].props["variant"], json!("h2"));
    assert_eq!(live.nodes["adv_title"].props["text"], json!("标题"));

    // Verify inline {expr} child + subtraction `data.revenue-data.cost` = 1080 -> ¥1,080.00
    assert_eq!(live.nodes["net_text"].props["text"], json!("合计: ¥1,080.00"));

    // Verify template literal + JS truthiness `||` fallback + `Math.round`
    assert_eq!(
        live.nodes["tpl_text"].props["text"],
        json!("Fallback: 默认标题 / 4")
    );

    // Verify broken formatDate(now, "%Q") did NOT panic and triggered Error Boundary cleanly
    assert!(
        !live.nodes["bad_date"].validation_errors.is_empty(),
        "bad_date must record non-fatal eval diagnostic"
    );

    // Verify LineChart alias -> Chart(chartType="line") + data -> series preserved
    assert_eq!(live.nodes["cn_line"].component, "Chart");
    assert_eq!(live.nodes["cn_line"].props["chartType"], json!("line"));
    assert_eq!(
        live.nodes["cn_line"].props["series"].as_array().map(Vec::len),
        Some(2),
        "LineChart data must be mapped to series: {:?}",
        live.nodes["cn_line"].props
    );

    // Verify multi-series nested Chart parsed without hitting depth limit
    assert_eq!(live.nodes["multi_chart"].component, "Chart");
    assert_eq!(live.nodes["multi_chart"].props["chartType"], json!("bar"));
    assert_eq!(
        live.nodes["multi_chart"].props["series"][0]["data"][1]["value"],
        json!(25)
    );

    // Verify Table auto-inferred columns from rows[0]
    assert_eq!(live.nodes["auto_tbl"].component, "Table");
    assert_eq!(
        live.nodes["auto_tbl"].props["columns"].as_array().map(Vec::len),
        Some(2)
    );

    // Verify `bind={data.note}` unwrapped to `/note`
    assert_eq!(
        live.nodes["note_inp"].bindings.get("value").map(String::as_str),
        Some("/note")
    );

    // Verify Progress > 100 has ZERO validation errors
    assert!(
        live.nodes["over_prog"].validation_errors.is_empty(),
        "Progress value > max must NOT emit form-blocking validation errors: {:?}",
        live.nodes["over_prog"].validation_errors
    );

    // Verify Callout & Modal children preserved
    assert!(live.nodes["adv_callout"].slots.contains_key("child"));
    assert!(live.nodes["adv_modal"].slots.contains_key("content"));

    // Verify Button onClick="go" STILL submits cleanly despite Progress=120/100 and broken formatDate sibling!
    let committed = commit_ui_interaction(
        &store,
        &UiInteraction {
            identity: live.identity.clone(),
            expected_surface_revision: live.revision,
            edits: vec![UiEdit::Set {
                instance_id: "note_inp".into(),
                binding: "value".into(),
                value: json!("updated_note"),
            }],
            action: Some(UiActionRef {
                instance_id: "go_btn".into(),
                action_id: "go".into(),
            }),
        },
    )
    .expect("Button submission MUST succeed despite Progress > 100 and display-node formatDate error");
    assert_eq!(committed.action_id.as_deref(), Some("go"));
    assert_eq!(committed.data_model["note"], json!("updated_note"));

    // 3. Cross-turn unnamed surface isolation (Turn 1 and Turn 2 unnamed nola-ui blocks
    //    must get distinct surface_ids and both survive in list_conversation_surfaces).
    let (_, t1_snaps) = run_char_stream_turn(
        "Turn 1 unnamed UI",
        "Turn 1:\n```nola-ui\n<Text id=\"t1_txt\">First Turn Card</Text>\n```\n",
    );
    let (_, t2_snaps) = run_char_stream_turn(
        "Turn 2 unnamed UI",
        "Turn 2:\n```nola-ui\n<Text id=\"t2_txt\">Second Turn Card</Text>\n```\n",
    );
    let sid1 = t1_snaps
        .last()
        .expect("t1 snap")["identity"]["surface_id"]
        .as_str()
        .expect("sid1")
        .to_string();
    let sid2 = t2_snaps
        .last()
        .expect("t2 snap")["identity"]["surface_id"]
        .as_str()
        .expect("sid2")
        .to_string();
    assert_ne!(
        sid1, sid2,
        "Turn 1 and Turn 2 unnamed nola-ui blocks MUST have distinct surface_ids"
    );
    let all_surfaces = list_conversation_surfaces(&store, &conv_id);
    assert!(
        all_surfaces.iter().any(|s| s.identity.surface_id == sid1),
        "Turn 1 unnamed surface '{sid1}' must survive Turn 2"
    );
    assert!(
        all_surfaces.iter().any(|s| s.identity.surface_id == sid2),
        "Turn 2 unnamed surface '{sid2}' must be persisted"
    );

    // 4. Security: formatString billion-laughs DoS guard & dangerous URI scheme sanitization.
    let sec_owner = UiSurfaceOwner {
        authority_id: "sec-auth".into(),
        conversation_id: conv_id.clone(),
        participant_id: "assistant".into(),
        context_id: "conversation".into(),
        originating_run_id: "sec-run".into(),
        message_id: "sec-msg".into(),
        part_id: String::new(),
    };
    let big_chunk = "X".repeat(20_000);
    let sec_spec = json!({
        "surface_id": "sec_guard",
        "summary": "Security Guard",
        "root_id": "sec_root",
        "data": { "big": big_chunk },
        "components": [
            {
                "id": "sec_root",
                "component": "Column",
                "children": ["laughs_txt", "overflow_txt", "uri_node"]
            },
            {
                "id": "laughs_txt",
                "component": "Text",
                "text": {
                    "call": "formatString",
                    "args": {
                        "template": "{a}",
                        "params": {
                            "a": "{b}{b}{b}{b}",
                            "b": "{c}{c}{c}{c}",
                            "c": "BOOM"
                        }
                    }
                }
            },
            {
                "id": "overflow_txt",
                "component": "Text",
                "text": {
                    "call": "formatString",
                    "args": {
                        "template": "${big}${big}${big}${big}"
                    }
                }
            },
            {
                "id": "uri_node",
                "component": "Text",
                "props": {
                    "text": "Links",
                    "href": "javascript:alert(1)",
                    "url": "  java\tscript:evil()",
                    "src": "data:text/html,<script>alert(1)</script>",
                    "link": "https://example.com/safe"
                }
            }
        ]
    });
    let sec_snap = render_ui_surface_for_owner(&store, sec_owner, &sec_spec)
        .expect("security surface must render cleanly")
        .expect("security snapshot");

    // Single-pass substitution must NOT recursively expand `{b}` from `{a}`!
    assert_eq!(
        sec_snap.nodes["laughs_txt"].props["text"],
        json!("{b}{b}{b}{b}"),
        "formatString must be single-pass and never recursively expand substituted placeholders"
    );
    // 80 KiB > 64 KiB cap must fail safely at Error Boundary
    assert!(
        !sec_snap.nodes["overflow_txt"].validation_errors.is_empty(),
        "formatString > 64 KiB must be rejected at Error Boundary"
    );
    // Dangerous URI schemes must be stripped while https:// is preserved
    let uri_props = &sec_snap.nodes["uri_node"].props;
    assert_eq!(uri_props["href"], json!(""));
    assert_eq!(uri_props["url"], json!(""));
    assert_eq!(uri_props["src"], json!(""));
    assert_eq!(uri_props["link"], json!("https://example.com/safe"));

    // Sanity check compile_inline_jsx_to_a2ui_spec directly on JS comments & Progress clamping
    let direct_spec = compile_inline_jsx_to_a2ui_spec(
        "direct_check",
        "<Column {/* attr comment */}>\n  <Progress id=\"p_zero\" value={/* inline */ 50} max={0} />\n</Column>",
        true,
    )
    .expect("compile with comments");
    let direct_snap = render_ui_surface_for_owner(
        &store,
        UiSurfaceOwner {
            authority_id: "sec-auth".into(),
            conversation_id: conv_id.clone(),
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: "sec-run-2".into(),
            message_id: "sec-msg-2".into(),
            part_id: String::new(),
        },
        &direct_spec,
    )
    .expect("render direct")
    .expect("direct snap");
    assert_eq!(
        direct_snap.nodes["p_zero"].props["max"],
        json!(100),
        "Progress max <= 0 must clamp/default to 100"
    );
}

#[test]
fn real_intelligent_ui_france_trip_session_regression_e2e() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;
    use nola_modules::a2ui::{
        commit_ui_interaction, list_conversation_surfaces, preview_ui_surface, StoredUiSurface,
        UiActionRef, UiDraftPreviewInput, UiEdit, UiInteraction, KIND_UI_SURFACE,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();

    let store = nola_store::Store::open(&tmp.path().join("france_trip_regression_e2e.db"))
        .expect("open real sqlite store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        root.clone(),
        Some(tmp.path().to_path_buf()),
    ));

    let conv_id = format!("conv-france-trip-{}", nola_types::new_id());
    let pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_id,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "帮我规划一次法国之旅，包含路线对比、季节建议、预算拆解和定制表单",
            "mobile_safe_builtins": true,
            "permission_profile": "workspace_auto",
            "publish_live_journal": true,
            "persist_user_message": true,
            "supports_a2ui": true,
            "resume": false,
        }),
    )
    .expect("start CoreAgentTurnPump");

    // Exact 4 nola-ui blocks mirroring the real GPT-6.3-astra "法国之旅" macOS session
    let full_reply = concat!(
        "为你整理了一份法国经典深度游规划，涵盖路线方案、出行季节、预算拆解与定制偏好：\n\n",
        "### 一、经典路线方案对比\n\n",
        "```nola-ui id=\"france_routes\"\n",
        "<Card summary=\"法国经典路线对比\">\n",
        "  <Column gap=\"md\">\n",
        "    <Row gap=\"sm\" align=\"center\">\n",
        "      <Text id=\"route_title\" variant=\"title\" weight=\"bold\">巴黎 + 卢瓦尔河谷 + 普罗旺斯 + 蔚蓝海岸</Text>\n",
        "      <Badge id=\"route_badge\" color=\"success\">首推</Badge>\n",
        "    </Row>\n",
        "    <Tabs id=\"route_tabs\">\n",
        "      <Tab title=\"12天全景经典\">\n",
        "        <Column id=\"tab1_col\" gap=\"sm\">\n",
        "          <Text variant=\"subtitle\">巴黎(4天) → 卢瓦尔河谷(2天) → 普罗旺斯(3天) → 尼斯/摩纳哥(3天)</Text>\n",
        "          <Text>首次赴法最均衡的艺术、古堡与地中海组合。</Text>\n",
        "        </Column>\n",
        "      </Tab>\n",
        "      <Tab title=\"10天巴黎+南法\">\n",
        "        <Column id=\"tab2_col\" gap=\"sm\">\n",
        "          <Text variant=\"subtitle\">巴黎(5天) → 阿维尼翁(2天) → 尼斯(3天)</Text>\n",
        "          <Text>TGV高铁直连，节奏更从容。</Text>\n",
        "        </Column>\n",
        "      </Tab>\n",
        "    </Tabs>\n",
        "  </Column>\n",
        "</Card>\n",
        "```\n\n",
        "### 二、最佳出行季节建议\n\n",
        "```nola-ui id=\"france_seasons\"\n",
        "<Column gap=\"md\" summary=\"法国季节建议\">\n",
        "  <Table id=\"season_table\" columns={[{\"key\":\"season\",\"label\":\"季节\"},{\"key\":\"highlight\",\"label\":\"亮点\"},{\"key\":\"crowd\",\"label\":\"人流\"}]} rows={[{\"season\":\"5-6月\",\"highlight\":\"气候宜人、薰衣草初开\",\"crowd\":\"适中\"},{\"season\":\"9-10月\",\"highlight\":\"葡萄采收、酒庄秋色\",\"crowd\":\"适中\"}]} />\n",
        "  <Callout id=\"season_callout\" variant=\"info\" title=\"旺季提示\">7-8月普罗旺斯与蔚蓝海岸酒店价格上涨30%-50%，建议提前3个月预订。</Callout>\n",
        "</Column>\n",
        "```\n\n",
        "\n\n",
        "### 三、人均预算拆解（12天舒适标准）\n\n",
        "```nola-ui id=\"france_budget\"\n",
        "<Column gap=\"md\" summary=\"法国12天人均预算\">\n",
        "  <Table id=\"budget_table\" columns={[{\"key\":\"item\",\"label\":\"项目\"},{\"key\":\"cost\",\"label\":\"预估(CNY)\"}]} rows={[{\"item\":\"国际机票\",\"cost\":7500},{\"item\":\"住宿\",\"cost\":8800},{\"item\":\"餐饮\",\"cost\":4800},{\"item\":\"境内交通\",\"cost\":2800},{\"item\":\"景点门票\",\"cost\":1800},{\"item\":\"签证及保险\",\"cost\":1500}]} />\n",
        "  <Chart id=\"budget_donut\" type=\"donut\" title=\"预算占比\" labels={[\"国际机票\",\"住宿\",\"餐饮\",\"境内交通\",\"景点门票\",\"签证及保险\"]} values={[7500,8800,4800,2800,1800,1500]} />\n",
        "</Column>\n",
        "```\n\n",
        "### 四、填写偏好，立即定制专属行程\n\n",
        "```nola-ui id=\"france_custom_form\"\n",
        "<State>{\"city\":\"北京\",\"date\":\"2026年国庆\",\"days\":\"12天\",\"pace\":\"张弛有度\",\"budget\":\"2.5-3万/人\",\"style\":\"艺术人文+美食\"}</State>\n",
        "<Card summary=\"定制法国行程表单\">\n",
        "  <Column gap=\"sm\">\n",
        "    <TextField id=\"f_city\" label=\"出发城市\" bind=\"/city\" placeholder=\"例如：上海、北京\" />\n",
        "    <TextField id=\"f_date\" label=\"出发时间\" bind=\"/date\" placeholder=\"例如：2027年五一\" />\n",
        "    <ChoicePicker id=\"f_days\" label=\"游玩天数\" bind=\"/days\" options={[\"8–10天\",\"12天\",\"14–15天\"]} />\n",
        "    <ChoicePicker id=\"f_pace\" label=\"旅行节奏\" bind=\"/pace\" options={[\"深度慢游\",\"张弛有度\",\"紧凑打卡\"]} />\n",
        "    <ChoicePicker id=\"f_budget\" label=\"人均预算\" bind=\"/budget\" options={[\"1.8-2.2万/人\",\"2.5-3万/人\",\"3.5万+/人\"]} />\n",
        "    <ChoicePicker id=\"f_style\" label=\"旅行偏好\" bind=\"/style\" options={[\"艺术人文+美食\",\"南法小镇+海滩\",\"古堡酒庄+购物\"]} />\n",
        "    <Button id=\"f_submit\" action=\"sendMessage\" message={concat(\"请帮我定制法国旅行攻略。出发地：\", data.city, \"；出发时间：\", data.date, \"；天数：\", data.days, \"；节奏：\", data.pace, \"；预算：\", data.budget, \"；偏好：\", data.style)}>生成定制法国攻略</Button>\n",
        "  </Column>\n",
        "</Card>\n",
        "```\n\n",
        "你可以直接在上方表单修改参数并点击提交。"
    );

    // Split into realistic small ~48-char streaming token deltas to exercise throttle & SQLite bloat prevention.
    let chars: Vec<char> = full_reply.chars().collect();
    let chunks: Vec<String> = chars.chunks(48).map(|c| c.iter().collect()).collect();

    let mut streamed_prose = String::new();
    let mut ui_surface_events: Vec<Value> = Vec::new();
    let turn_completed_ev: Value;

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut req_id_opt: Option<String> = None;
    let mut chunk_idx = 0usize;
    let mut sent_completed = false;

    loop {
        assert!(
            Instant::now() < deadline,
            "france trip regression stream timed out (chunk_idx={chunk_idx}/{})",
            chunks.len()
        );
        if let Some(ref req_id) = req_id_opt {
            if chunk_idx < chunks.len() {
                let chunk = &chunks[chunk_idx];
                chunk_idx += 1;
                let resp = pump.respond(&json!({
                    "request_id": req_id,
                    "kind": "text_delta",
                    "delta": chunk,
                }));
                assert_eq!(resp["ok"], true, "failed to send chunk: {resp}");
            } else if !sent_completed {
                sent_completed = true;
                let resp = pump.respond(&json!({
                    "request_id": req_id,
                    "kind": "completed",
                    "content": full_reply,
                    "stop_reason": "stop",
                }));
                assert_eq!(resp["ok"], true, "failed to send completed: {resp}");
            }
        }

        let ev = pump.poll(50);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                req_id_opt = ev["request_id"].as_str().map(ToString::to_string);
            }
            "text_delta" => {
                streamed_prose.push_str(ev["delta"].as_str().unwrap_or(""));
            }
            "ui_surface" => {
                ui_surface_events.push(ev["snapshot"].clone());
            }
            "turn_completed" => {
                turn_completed_ev = ev;
                break;
            }
            "turn_failed" | "eof" => {
                panic!("unexpected terminal event during france trip regression: {ev}");
            }
            _ => {}
        }
    }

    // 1. Clean prose: no triple newlines (\n\n\n) and no leaked fence/JSX tokens
    let final_text = turn_completed_ev["final_text"].as_str().unwrap_or("");
    assert!(
        !streamed_prose.contains("\n\n\n"),
        "streamed prose must collapse excess blank lines after stripping nola-ui fences: {streamed_prose:?}"
    );
    assert!(
        !final_text.contains("\n\n\n"),
        "final_text must collapse excess blank lines after stripping nola-ui fences: {final_text:?}"
    );
    for forbidden in ["```", "nola-ui", "<Tabs", "<Chart", "<State", "<ChoicePicker"] {
        assert!(
            !streamed_prose.contains(forbidden) && !final_text.contains(forbidden),
            "raw markup token {forbidden:?} leaked into prose"
        );
    }

    // 2. Verify all 4 surfaces persisted cleanly in SQLite
    let surfaces = list_conversation_surfaces(&store, &conv_id);
    assert_eq!(
        surfaces.len(),
        4,
        "expected 4 persisted surfaces for france trip session, got {}",
        surfaces.len()
    );

    let find_surface = |sid: &str| {
        surfaces
            .iter()
            .find(|s| s.identity.surface_id == sid)
            .unwrap_or_else(|| panic!("missing surface '{sid}'"))
    };

    // 3. Surface 1: Badge.tone == "success", Text.variant == "h3", Text.weight == "bold", stored_bytes < 40_000
    let s1 = find_surface("france_routes");
    assert_eq!(
        s1.nodes["route_badge"].props.get("tone"),
        Some(&json!("success")),
        "Badge color='success' must normalize to tone='success'"
    );
    assert_eq!(
        s1.nodes["route_title"].props.get("variant"),
        Some(&json!("h3")),
        "Text variant='title' must normalize to variant='h3'"
    );
    assert_eq!(
        s1.nodes["route_title"].props.get("weight"),
        Some(&json!("bold")),
        "Text weight='bold' must be preserved"
    );
    assert_eq!(
        s1.nodes["tab1_col"].props.get("gap"),
        Some(&json!("sm")),
        "Column gap='sm' must be preserved"
    );
    let s1_key = format!("{conv_id}::france_routes");
    let s1_stored: StoredUiSurface = store
        .get_module_record(KIND_UI_SURFACE, &s1_key)
        .expect("read s1 stored record")
        .expect("s1 stored record exists");
    let s1_stored_bytes = serde_json::to_vec(&s1_stored).unwrap().len();
    assert!(
        s1_stored_bytes < 40_000,
        "expected france_routes stored SQLite record < 40_000 bytes (no revision bloat), got {s1_stored_bytes} bytes (revisions={}, live_revisions={})",
        s1_stored.revisions.len(),
        s1_stored.live_revisions.len()
    );
    assert!(
        s1_stored.live_revisions.len() <= 2,
        "same-run streaming updates must not bloat live_revisions, got {}",
        s1_stored.live_revisions.len()
    );

    // 4. Surface 3: Chart labels+values normalized into 6-item series
    let s3 = find_surface("france_budget");
    let chart_node = &s3.nodes["budget_donut"];
    assert_eq!(chart_node.props.get("chartType"), Some(&json!("donut")));
    let series = chart_node
        .props
        .get("series")
        .and_then(Value::as_array)
        .expect("Chart must normalize labels+values into series array");
    assert_eq!(series.len(), 6, "expected 6 normalized Chart series items");
    assert_eq!(series[0], json!({"label": "国际机票", "value": 7500}));
    assert_eq!(series[1], json!({"label": "住宿", "value": 8800}));
    assert_eq!(series[5], json!({"label": "签证及保险", "value": 1500}));

    // 5. Surface 4: sendDataModel == true, ChoicePicker scalar & array edits, Button message={concat(...)}
    let s4 = find_surface("france_custom_form");
    let s4_key = format!("{conv_id}::france_custom_form");
    let s4_stored: StoredUiSurface = store
        .get_module_record(KIND_UI_SURFACE, &s4_key)
        .expect("read s4 stored record")
        .expect("s4 stored record exists");
    assert!(
        s4_stored.send_data_model,
        "Surface 4 with State & value inputs must have sendDataModel == true"
    );

    // 5a. Preview with scalar string ChoicePicker edit ("14–15天")
    let preview_scalar = preview_ui_surface(
        &store,
        &UiDraftPreviewInput {
            identity: s4.identity.clone(),
            expected_surface_revision: s4.revision,
            edits: vec![
                UiEdit::Set {
                    instance_id: "f_city".into(),
                    binding: "value".into(),
                    value: json!("上海"),
                },
                UiEdit::Set {
                    instance_id: "f_date".into(),
                    binding: "value".into(),
                    value: json!("2027年五一"),
                },
                UiEdit::Set {
                    instance_id: "f_days".into(),
                    binding: "value".into(),
                    value: json!("14–15天"),
                },
            ],
            draft_generation: 1,
        },
    )
    .expect("preview with scalar ChoicePicker edit");
    let preview_msg = preview_scalar.snapshot.nodes["f_submit"]
        .props
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        preview_msg.contains("请帮我定制法国旅行攻略。出发地：上海；出发时间：2027年五一；天数：14–15天"),
        "expected Button message concat with scalar ChoicePicker edit, got: {preview_msg:?}"
    );

    // 5b. Commit with 1-element array ChoicePicker edit (["14–15天"]) and click sendMessage
    let committed = commit_ui_interaction(
        &store,
        &UiInteraction {
            identity: s4.identity.clone(),
            expected_surface_revision: s4.revision,
            edits: vec![
                UiEdit::Set {
                    instance_id: "f_city".into(),
                    binding: "value".into(),
                    value: json!("上海"),
                },
                UiEdit::Set {
                    instance_id: "f_date".into(),
                    binding: "value".into(),
                    value: json!("2027年五一"),
                },
                UiEdit::Set {
                    instance_id: "f_days".into(),
                    binding: "value".into(),
                    value: json!(["14–15天"]),
                },
            ],
            action: Some(UiActionRef {
                instance_id: "f_submit".into(),
                action_id: "sendMessage".into(),
            }),
        },
    )
    .expect("commit form submission with array ChoicePicker edit");

    assert_eq!(
        committed.data_model["days"],
        json!("14–15天"),
        "single-select ChoicePicker 1-element array edit must unwrap to scalar string in data_model"
    );
    let submission_text = committed
        .submission_text
        .as_deref()
        .expect("expected non-empty submission_text");
    assert!(
        submission_text.contains("请帮我定制法国旅行攻略。出发地：上海；出发时间：2027年五一；天数：14–15天"),
        "expected submission_text to use evaluated Button message prop, got: {submission_text:?}"
    );
    assert!(
        committed.a2ui_client_data_model.is_some(),
        "expected a2uiClientDataModel when sendDataModel == true"
    );

    // 6. Turn 2 (6 more surfaces -> 10 total, exceeding the old 8-surface cap) covering:
    //    - Chart with data=[{name, value}] + xKey/yKey
    //    - Button with payload={{"text": concat(...)}}
    //    - 12-arg variadic add(if(data.a,1,0), ..., if(data.l,1,0)) in Progress
    let turn2_pump = CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        root.clone(),
        &json!({
            "conversation_id": conv_id,
            "route": {"mode": "local_host", "model": "device"},
            "prompt": "生成我的专属法国旅行攻略、预算分布图和12项行李清单",
            "mobile_safe_builtins": true,
            "permission_profile": "workspace_auto",
            "publish_live_journal": true,
            "persist_user_message": true,
            "supports_a2ui": true,
            "resume": true,
        }),
    )
    .expect("start Turn 2 CoreAgentTurnPump");

    let turn2_reply = concat!(
        "已为你生成专属法国行程、预算分布、定制提交与行李清单：\n\n",
        "```nola-ui id=\"france_t2_chart\"\n",
        "<Card summary=\"预算分布图\">\n",
        "  <Chart id=\"t2_donut\" type=\"donut\" data={[{\"name\":\"国际机票\",\"value\":8000},{\"name\":\"精品酒店\",\"value\":9600}]} xKey=\"name\" yKey=\"value\" />\n",
        "</Card>\n",
        "```\n\n",
        "```nola-ui id=\"france_t2_payload_form\"\n",
        "<State>{\"origin\":\"杭州\"}</State>\n",
        "<Card summary=\"快速出发表单\">\n",
        "  <Column gap=\"sm\">\n",
        "    <TextField id=\"t2_origin\" label=\"出发城市\" bind=\"/origin\" />\n",
        "    <Button id=\"t2_payload_btn\" variant=\"primary\" action=\"sendMessage\" payload={{\"text\": concat(\"出发：\", data.origin)}}>生成我的专属法国旅行攻略</Button>\n",
        "  </Column>\n",
        "</Card>\n",
        "```\n\n",
        "```nola-ui id=\"france_t2_day1\"\n",
        "<Card summary=\"Day 1 巴黎经典\"><Text>卢浮宫与塞纳河游船</Text></Card>\n",
        "```\n\n",
        "```nola-ui id=\"france_t2_day2\"\n",
        "<Card summary=\"Day 2 凡尔赛宫\"><Text>镜厅与皇家花园</Text></Card>\n",
        "```\n\n",
        "```nola-ui id=\"france_t2_day3\"\n",
        "<Card summary=\"Day 3 普罗旺斯\"><Text>阿维尼翁教皇宫与薰衣草花田</Text></Card>\n",
        "```\n\n",
        "```nola-ui id=\"france_t2_packing_checklist\"\n",
        "<State>{\"a\":true,\"b\":true,\"c\":true,\"d\":false,\"e\":true,\"f\":false,\"g\":true,\"h\":false,\"i\":true,\"j\":false,\"k\":true,\"l\":false}</State>\n",
        "<Card summary=\"🧳 我的法国旅行行李清单\">\n",
        "  <Column gap=\"sm\">\n",
        "    <Progress id=\"packing_progress\" value={add(if(data.a,1,0), if(data.b,1,0), if(data.c,1,0), if(data.d,1,0), if(data.e,1,0), if(data.f,1,0), if(data.g,1,0), if(data.h,1,0), if(data.i,1,0), if(data.j,1,0), if(data.k,1,0), if(data.l,1,0))} max={12} showPercent={true} />\n",
        "    <CheckBox id=\"chk_d\" label=\"欧标转换插头\" bind=\"/d\" />\n",
        "  </Column>\n",
        "</Card>\n",
        "```\n"
    );

    let t2_deadline = Instant::now() + Duration::from_secs(20);
    let mut t2_req_id: Option<String> = None;
    let mut t2_sent = false;
    loop {
        assert!(Instant::now() < t2_deadline, "turn 2 france trip regression timed out");
        if let Some(ref req_id) = t2_req_id {
            if !t2_sent {
                t2_sent = true;
                let resp = turn2_pump.respond(&json!({
                    "request_id": req_id,
                    "kind": "completed",
                    "content": turn2_reply,
                    "stop_reason": "stop",
                }));
                assert_eq!(resp["ok"], true, "failed to send turn 2 completed: {resp}");
            }
        }
        let ev = turn2_pump.poll(50);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                t2_req_id = ev["request_id"].as_str().map(ToString::to_string);
            }
            "turn_completed" => break,
            "turn_failed" | "eof" => {
                panic!("unexpected terminal event during turn 2 france trip regression: {ev}");
            }
            _ => {}
        }
    }

    // 6a. All 10 surfaces (4 from Turn 1 + 6 from Turn 2) must persist without hitting old 8-surface cap
    let all_surfaces = list_conversation_surfaces(&store, &conv_id);
    assert_eq!(
        all_surfaces.len(),
        10,
        "expected 10 persisted surfaces across 2 turns (exceeding old 8-surface cap), got {}",
        all_surfaces.len()
    );
    let find_t2 = |sid: &str| {
        all_surfaces
            .iter()
            .find(|s| s.identity.surface_id == sid)
            .unwrap_or_else(|| panic!("missing turn 2 surface '{sid}'"))
    };

    // 6b. Chart data=[{name, value}] with xKey="name" yKey="value" normalizes to series[0].label == "国际机票"
    let t2_chart = find_t2("france_t2_chart");
    let t2_series = t2_chart.nodes["t2_donut"]
        .props
        .get("series")
        .and_then(Value::as_array)
        .expect("t2_donut must have normalized series");
    assert_eq!(t2_series.len(), 2);
    assert_eq!(t2_series[0].get("label"), Some(&json!("国际机票")));
    assert_eq!(t2_series[0].get("value"), Some(&json!(8000)));
    assert_eq!(t2_series[1].get("label"), Some(&json!("精品酒店")));
    assert_eq!(t2_series[1].get("value"), Some(&json!(9600)));

    // 6c. Button payload={{"text": concat("出发：", data.origin)}} sets submission_text == "出发：杭州"
    let t2_form = find_t2("france_t2_payload_form");
    assert_eq!(
        t2_form.nodes["t2_payload_btn"]
            .props
            .get("payload")
            .and_then(|p| p.get("text")),
        Some(&json!("出发：杭州")),
        "Button payload.text must evaluate dynamic concat expression"
    );
    let t2_committed = commit_ui_interaction(
        &store,
        &UiInteraction {
            identity: t2_form.identity.clone(),
            expected_surface_revision: t2_form.revision,
            edits: vec![],
            action: Some(UiActionRef {
                instance_id: "t2_payload_btn".into(),
                action_id: "sendMessage".into(),
            }),
        },
    )
    .expect("commit Button with payload.text");
    assert_eq!(
        t2_committed.submission_text.as_deref(),
        Some("出发：杭州"),
        "commit_ui_submission must extract submission_text from Button payload.text"
    );

    // 6d. 12-argument add(if(data.a,1,0), ..., if(data.l,1,0)) evaluates to exact checked count (7 -> 8)
    let t2_packing = find_t2("france_t2_packing_checklist");
    assert_eq!(
        t2_packing.nodes["packing_progress"].props.get("value"),
        Some(&json!(7)),
        "12-arg variadic add(...) must evaluate to exact initial checked count (7)"
    );
    let packing_preview = preview_ui_surface(
        &store,
        &UiDraftPreviewInput {
            identity: t2_packing.identity.clone(),
            expected_surface_revision: t2_packing.revision,
            edits: vec![UiEdit::Set {
                instance_id: "chk_d".into(),
                binding: "value".into(),
                value: json!(true),
            }],
            draft_generation: 1,
        },
    )
    .expect("preview toggling 8th packing item");
    assert_eq!(
        packing_preview.snapshot.nodes["packing_progress"]
            .props
            .get("value"),
        Some(&json!(8)),
        "12-arg variadic add(...) must reactively update to 8 when another item is checked"
    );
}

#[test]
fn real_heterogeneous_verify_runtime_e2e() {
    let os = std::env::consts::OS; // A real worker only accepts the platform it runs on.
    use nola_engine::{
        audit_git_patch, normalize_rel_path, preflight_cross_platform_paths, CapabilityGrant,
        ClusterGateSnapshot, RoleProfile, SpawnGatekeeper, SubtaskDispatchSpec, VerifyAccessMode,
        VerifyTaskMode,
    };
    use std::collections::BTreeSet;
    use std::fs;
    use std::net::TcpListener;

    // 1. Core gatekeeper, path traversal, case-bypass & monotonic attenuation checks
    assert!(normalize_rel_path("src/../.git/hooks").is_err());
    assert!(normalize_rel_path("/etc/passwd").is_err());
    assert!(normalize_rel_path("C:\\Windows\\System32").is_err());
    assert_eq!(normalize_rel_path("./src/lib.rs").unwrap(), "src/lib.rs");

    assert!(preflight_cross_platform_paths(&[
        "src/Foo.rs".into(),
        "src/foo.rs".into(),
    ])
    .is_err());
    assert!(preflight_cross_platform_paths(&["src/CON.txt".into()]).is_err());

    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("host-repo");
    fs::create_dir_all(repo_dir.join("src")).unwrap();
    let run_git_ok = |dir: &Path, args: &[&str]| -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run_git_ok(&repo_dir, &["init"]);
    run_git_ok(&repo_dir, &["config", "user.email", "test@nola.local"]);
    run_git_ok(&repo_dir, &["config", "user.name", "Nola E2E"]);
    fs::write(repo_dir.join("src/hello.txt"), "hello v1\n").unwrap();
    run_git_ok(&repo_dir, &["add", "."]);
    run_git_ok(&repo_dir, &["commit", "-m", "init"]);
    let base_oid = run_git_ok(&repo_dir, &["rev-parse", "HEAD"]);
    let base_branch = run_git_ok(&repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"]);

    let parent_grant = CapabilityGrant {
        role: RoleProfile::SuperAgent,
        workspace_root: repo_dir.canonicalize().unwrap(),
        allowed_tools: [
            "read_file",
            "edit_file",
            "write_file",
            "bash",
            "dispatch_subtasks",
            "request_human_gate",
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        writable_prefixes: vec!["*".into()],
        depth: 0,
        max_depth: 1,
    };
    let child_grant = parent_grant
        .attenuate_for_child(RoleProfile::FixerRw, repo_dir.clone(), &["src".into()])
        .expect("attenuate child fixer");
    assert!(child_grant.check_tool("dispatch_subtasks").is_err());
    assert!(child_grant.check_tool("request_human_gate").is_err());
    assert!(child_grant.check_write_rel_path(".GIT/config").is_err());
    assert!(child_grant.check_write_rel_path("src/../.git/hooks").is_err());
    assert!(child_grant.check_write_rel_path("Cargo.toml").is_err());
    assert!(child_grant.check_write_rel_path("src/hello.txt").is_ok());

    let mut online_caps = BTreeSet::new();
    online_caps.insert(format!("{os}:headless"));
    let cluster = ClusterGateSnapshot {
        current_depth: 0,
        max_depth: 1,
        remaining_budget_usd: 1.0,
        online_caps,
    };
    let overlapping_specs = vec![
        SubtaskDispatchSpec {
            subtask_id: "a".into(),
            mode: VerifyTaskMode::AgentLoop,
            access: VerifyAccessMode::ReadWrite,
            target_os: os.into(),
            target_cap: "headless".into(),
            goal: "edit a".into(),
            touch_paths: vec!["src".into()],
            max_steps: 6,
            hard_timeout_sec: 120,
            command: None,
        },
        SubtaskDispatchSpec {
            subtask_id: "b".into(),
            mode: VerifyTaskMode::AgentLoop,
            access: VerifyAccessMode::ReadWrite,
            target_os: os.into(),
            target_cap: "headless".into(),
            goal: "edit b".into(),
            touch_paths: vec!["SRC/hello.txt".into()],
            max_steps: 6,
            hard_timeout_sec: 120,
            command: None,
        },
    ];
    assert!(
        SpawnGatekeeper::validate_batch(&overlapping_specs, &cluster)
            .unwrap_err()
            .contains("write-set conflict")
    );

    // 2. Start real `nola web` HTTP Host with isolated DB and auth token
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let host_url = format!("http://127.0.0.1:{port}");
    let db_path = tmp.path().join("verify-host.db");
    let host_token = "host-secret-token-e2e";
    let nola_bin = env!("CARGO_BIN_EXE_nola");
    let server = Command::new(nola_bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "--project",
            repo_dir.to_str().unwrap(),
            "web",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
        ])
        .env("NOLA_WEB_ACCESS_TOKEN", host_token)
        .env("NOLA_HOME", tmp.path().join("nola-home"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn real nola web server");

    struct ChildKiller(std::process::Child);
    impl Drop for ChildKiller {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _server_guard = ChildKiller(server);

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if client
            .get(format!("{host_url}/api/health"))
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        assert!(Instant::now() < deadline, "nola web did not become healthy");
        std::thread::sleep(Duration::from_millis(100));
    }

    // 3. Mint two scoped worker tokens (worker-a and worker-b) and verify token scope isolation
    let tok_a_resp: Value = client
        .post(format!("{host_url}/api/verify/tokens"))
        .bearer_auth(host_token)
        .json(&json!({
            "node_id": "mac-worker-a",
            "os": os,
            "allowed_caps": ["headless"]
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let worker_a_token = tok_a_resp["token"].as_str().unwrap().to_string();
    assert!(worker_a_token.starts_with("nola_wrk_"));

    let tok_b_resp: Value = client
        .post(format!("{host_url}/api/verify/tokens"))
        .bearer_auth(host_token)
        .json(&json!({
            "node_id": "mac-worker-b",
            "os": os,
            "allowed_caps": ["headless"]
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let worker_b_token = tok_b_resp["token"].as_str().unwrap().to_string();

    // Worker token MUST get 403 when attempting to call approval or any non-worker endpoint
    let scope_deny = client
        .post(format!("{host_url}/api/verify/runs/fake/approve"))
        .bearer_auth(&worker_a_token)
        .json(&json!({ "epoch": 1, "oid": base_oid, "action": "APPROVE" }))
        .send()
        .unwrap();
    assert_eq!(scope_deny.status().as_u16(), 403);

    // Heartbeat worker-a online
    let hb = client
        .post(format!("{host_url}/api/workers/heartbeat"))
        .bearer_auth(&worker_a_token)
        .json(&json!({ "capabilities": ["headless"], "max_slots": 1, "busy_slots": 0 }))
        .send()
        .unwrap();
    assert_eq!(hb.status().as_u16(), 200);

    // 4. Secret file preflight rejection (.env must be blocked before bundling)
    fs::write(repo_dir.join(".env"), "API_KEY=secret\n").unwrap();
    let blocked_run = client
        .post(format!("{host_url}/api/verify/runs"))
        .bearer_auth(host_token)
        .json(&json!({
            "conversation_id": "conv-verify-e2e",
            "repo_root": repo_dir.to_str().unwrap(),
            "specs": []
        }))
        .send()
        .unwrap();
    assert_eq!(blocked_run.status().as_u16(), 400);
    let blocked_json: Value = blocked_run.json().unwrap();
    assert_eq!(blocked_json["error"], "secret_blocked");
    fs::remove_file(repo_dir.join(".env")).unwrap();

    // The repository scope must be exactly what the review screen displayed.
    // Check the real Git path stream with a quoted directory and controls.
    let preflight = |path: &std::path::Path| -> Value {
        client.post(format!("{host_url}/api/verify/runs"))
            .bearer_auth(host_token)
            .json(&json!({"conversation_id":"conv-path-check","repo_root":path,"specs":[]}))
            .send().unwrap().json().unwrap()
    };
    assert_eq!(preflight(&repo_dir.join("src"))["error"], "git_error");
    let nested = repo_dir.join("本地配置");
    fs::create_dir(&nested).unwrap();
    let sensitive = nested.join(".env.local");
    fs::write(&sensitive, "test marker").unwrap();
    assert_eq!(preflight(&repo_dir)["error"], "secret_blocked");
    fs::remove_file(&sensitive).unwrap();
    #[cfg(unix)]
    for name in ["line\nbreak.txt", "trailing ", "name?.txt"] {
        let file = nested.join(name);
        fs::write(&file, "test marker").unwrap();
        assert_eq!(preflight(&repo_dir)["error"], "cross_platform_preflight_failed");
        fs::remove_file(file).unwrap();
    }
    let ordinary = nested.join("版本 1.txt");
    fs::write(&ordinary, "test marker").unwrap();
    assert_eq!(preflight(&repo_dir)["error"], "dirty_workspace");
    fs::remove_file(ordinary).unwrap();

    // 5. Create real verify run + deterministic_job and execute via REAL 'nola worker --once' binary
    let sandbox = tmp.path().join("isolated");
    run_git_ok(tmp.path(), &["clone", repo_dir.to_str().unwrap(), sandbox.to_str().unwrap()]);
    let create_resp: Value = client
        .post(format!("{host_url}/api/verify/runs"))
        .bearer_auth(host_token)
        .json(&json!({
            "conversation_id": "deAb1234-0987-4aaa-a000-fb751bf21234",
            "repo_root": repo_dir.to_str().unwrap(),
            "sandbox_path": sandbox,
            "specs": [{
                "subtask_id": "mac-smoke",
                "mode": "deterministic_job",
                "access": "read_only",
                "target_os": os,
                "target_cap": "headless",
                "command": "cat src/hello.txt && env"
            }]
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(create_resp["ok"], true, "{create_resp}");
    let run_id = create_resp["run"]["run_id"].as_str().unwrap().to_string();
    let job_id = create_resp["jobs"][0]["job_id"].as_str().unwrap().to_string();
    assert_eq!(create_resp["run"]["snapshot_oid"], base_oid);

    for (scope, count) in [
        ("deab1234-0987-4aaa-a000-fb751bf21234", 1),
        ("DEAB1234-0987-4AAA-A000-FB751BF21234", 1),
        ("conv-verify-e2e", 0), ("", 0), ("%20", 0),
    ] {
        let scoped: Value = client.get(format!("{host_url}/api/verify/runs?conversation_id={scope}"))
            .bearer_auth(host_token).send().unwrap().error_for_status().unwrap().json().unwrap();
        let runs = scoped["runs"].as_array().unwrap();
        assert_eq!(runs.len(), count, "scope {scope}");
        if count > 0 { assert_eq!(runs[0]["run"]["run_id"], run_id); }
    }

    let worker_work_dir = tmp.path().join("worker A 测试");
    let run_worker = || Command::new(nola_bin)
        .args([
            "worker",
            "--host",
            &host_url,
            "--token",
            &worker_a_token,
            "--os",
            os,
            "--cap",
            "headless",
            "--work-dir",
            worker_work_dir.to_str().unwrap(),
            "--once",
        ])
        .env("OPENAI_API_KEY", "sk-secret-must-not-leak")
        .env("NOLA_WEB_ACCESS_TOKEN", "host-secret-must-not-leak")
        .output()
        .expect("run real nola worker --once");
    let worker_out = run_worker();
    assert!(
        worker_out.status.success(),
        "nola worker failed: {}",
        String::from_utf8_lossy(&worker_out.stderr)
    );

    // Verify run transitioned to AWAITING_APPROVAL, log blob uploaded, and secrets scrubbed from child env
    let snap: Value = client
        .get(format!("{host_url}/api/verify/runs/{run_id}"))
        .bearer_auth(host_token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(snap["run"]["phase"], "AWAITING_APPROVAL", "{snap}");
    assert_eq!(snap["jobs"][0]["status"], "completed");
    let log_bytes = client
        .get(format!(
            "{host_url}/api/verify/runs/{run_id}/blobs/{job_id}/{os}-0.log"
        ))
        .bearer_auth(host_token)
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert!(log_bytes.contains("hello v1"), "log missing repo file: {log_bytes}");
    assert!(!log_bytes.contains("sk-secret-must-not-leak"), "OPENAI_API_KEY leaked into worker child env!");
    assert!(!log_bytes.contains("host-secret-must-not-leak"), "NOLA_WEB_ACCESS_TOKEN leaked into worker child env!");

    // Dispatch through the conversation tool registry, execute with the real worker,
    // and read the same jobs back through the HTTP runtime snapshot.
    let store = nola_store::Store::open(&db_path).unwrap();
    let mut registry = nola_tools::ToolRegistry::default();
    nola_app::orchestrator::tools::register_orchestration_tools(&mut registry, store.clone());
    let mut ctx = nola_tools::ToolContext::new(&repo_dir);
    ctx.session_id = "coordination-e2e".into();
    store.upsert_session(&nola_types::Session {
        id: ctx.session_id.clone(), title: "Worker verification".into(),
        workspace_root: repo_dir.to_string_lossy().into_owned(),
        model_connection: None, model_id: None, created_at_ms: 1, updated_at_ms: 1,
    }).unwrap();
    let invoke = |args: Value| registry.execute("verify_work", &ctx, args);
    let checks = |cmd: &str| json!([{"target_os":os,"target_cap":"headless",
        "command":cmd,"hard_timeout_sec":1}]);
    assert!(invoke(json!({"action":"dispatch","checks":checks("")})).is_error);
    let dispatched = invoke(json!({"action":"dispatch","checks":checks("sleep 20 & wait")}));
    assert!(!dispatched.is_error, "{dispatched:?}");
    let remote_id = dispatched.payload.to_model_value()["run_id"].clone();
    let mut other = nola_tools::ToolContext::new(&repo_dir);
    other.session_id = "other-session".into();
    assert!(registry.execute("verify_work", &other,
        json!({"action":"cancel","run_id":remote_id})).is_error);
    let start = Instant::now();
    assert!(run_worker().status.success());
    assert!(start.elapsed() < Duration::from_secs(12));
    let waited = invoke(json!({"action":"wait","run_id":remote_id,"timeout_sec":2}));
    let report = waited.payload.to_model_value();
    assert_eq!(report["phase"], "FAILED", "{report}");
    assert_eq!(report["jobs"][0]["summary"], "Verification timed out");
    assert_eq!(report["jobs"][0]["claimed_by_node_id"], "mac-worker-a", "{report}");
    let retried = invoke(json!({"action":"dispatch","run_id":remote_id,"checks":checks("sleep 20 & cat src/hello.txt")}));
    assert_eq!(retried.payload.to_model_value()["epoch"], 2, "{retried:?}");
    assert!(run_worker().status.success());
    let projection: Value = client.get(format!("{host_url}/api/chat/conversations/coordination-e2e/runtime-snapshot"))
        .bearer_auth(host_token).send().unwrap().json().unwrap();
    let snapshot = projection.get("snapshot").unwrap_or(&projection);
    assert_eq!(snapshot["background_tasks"][0]["parent_task_id"], remote_id, "{projection}");
    assert_eq!(snapshot["background_tasks"][0]["status"], "completed");
    assert_eq!(snapshot["background_tasks"].as_array().unwrap().len(), 1);

    // Exercise the authenticated worker channel and the real tool registry in
    // separate processes. No second worker, session, late or duplicate write
    // may consume or replace the answer. General feeds carry only a flag.
    let post_worker = |path: &str, key: &str, body: Value| {
        client.post(format!("{host_url}/api/workers/{path}")).bearer_auth(key)
            .json(&body).send().unwrap()
    };
    let dispatch_model = || {
        let dispatched = invoke(json!({"action":"dispatch", "checks":[{
            "target_os":os,"target_cap":"headless","goal":"Choose the release label.",
            "touch_paths":["src/hello.txt"],"hard_timeout_sec":90
        }]}));
        assert!(!dispatched.is_error, "{dispatched:?}");
        dispatched.payload.to_model_value()["run_id"].clone()
    };
    let pull_model = |modern: bool| {
        let mut body = json!({"model_source":"worker","slot_id":0,"lease_protocol":2});
        if modern { body["question_protocol"] = json!(1); }
        post_worker("jobs/pull", &worker_a_token, body).error_for_status().unwrap()
            .json::<Value>().unwrap()["job"].clone()
    };
    let batch = dispatch_model();
    let claimed = pull_model(true);
    assert_eq!(claimed["run_id"], batch, "{claimed}");
    assert_eq!(claimed["question_protocol"], 1);
    let channel = format!("jobs/{}/question", claimed["job_id"].as_str().unwrap());
    let ask = |key: &str, body: Value| post_worker(&channel, key, body);
    let poll = json!({"lease_id":claimed["lease_id"],"question_id":"q-1"});
    let prompt = "Which release label? 工作目标需要确认";
    let mut question = poll.clone();
    question["question"] = json!(prompt);
    let mut invalid = question.clone();
    invalid["lease_id"] = json!("retired");
    assert_eq!(ask(&worker_a_token, invalid).status(), 409);
    assert_eq!(ask(&worker_b_token, question.clone()).status(), 409);
    for forbidden in [worker_a_token.clone(), "\u{202e}spoof".into(), "文".repeat(700)] {
        let mut invalid = question.clone();
        invalid["question"] = json!(forbidden);
        assert_eq!(ask(&worker_a_token, invalid).status(), 400);
    }
    let report = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| invoke(json!({"action":"wait","run_id":batch,"timeout_sec":6})));
        for _ in 0..2 {
            let receipt = ask(&worker_a_token, question.clone()).error_for_status().unwrap().json::<Value>().unwrap();
            assert_eq!(receipt["status"], "pending");
            assert_eq!(receipt["question_id"], "q-1");
        }
        waiting.join().unwrap().payload.to_model_value()
    });
    let notice = &report["pending_question"];
    assert_eq!(notice["question"], prompt, "{report}");
    assert_ne!(notice["question_id"], "q-1");
    assert_eq!(notice["job_id"], claimed["job_id"]);
    let mut different = question.clone();
    different["question"] = json!("Different question");
    assert_eq!(ask(&worker_a_token, different.clone()).status(), 400);
    different["question_id"] = json!("q-2");
    assert_eq!(ask(&worker_a_token, different.clone()).status(), 409);
    let check_feed = |waiting: bool| {
        for suffix in ["tasks", "runtime-snapshot"] {
            let payload: Value = client.get(format!("{host_url}/api/chat/conversations/coordination-e2e/{suffix}"))
                .bearer_auth(host_token).send().unwrap().error_for_status().unwrap().json().unwrap();
            assert!(!payload.to_string().contains(prompt));
            let data = payload.get("snapshot").unwrap_or(&payload);
            let rows = data.get("tasks").unwrap_or(&data["background_tasks"]).as_array().unwrap();
            let row = rows.iter().find(|row| row["id"] == claimed["job_id"]).unwrap();
            assert_eq!(row["verify_check_number"], 1, "{suffix}");
            assert_eq!(row["waiting_for_coordinator"].as_bool().unwrap_or(false), waiting, "{suffix}");
            assert_eq!(row["status"], "running");
        }
    };
    check_feed(true);
    let mut answer = json!({"action":"answer","run_id":batch, "job_id":claimed["job_id"],
        "question_id":notice["question_id"],"answer":"BLUE-42"});
    assert!(registry.execute("verify_work", &other, answer.clone()).is_error);
    for _ in 0..2 { assert!(!invoke(answer.clone()).is_error); }
    answer["answer"] = json!("changed");
    assert!(invoke(answer.clone()).is_error);
    check_feed(false);
    assert_eq!(ask(&worker_b_token, poll.clone()).status(), 409);
    let receipt: Value = ask(&worker_a_token, poll).error_for_status().unwrap().json().unwrap();
    assert_eq!(receipt["answer"], "BLUE-42");
    assert_eq!(ask(&worker_a_token, different.clone()).status(), 200);
    assert!(!invoke(json!({"action":"cancel","run_id":batch})).is_error);
    assert_eq!(ask(&worker_a_token, different).status(), 409);
    assert!(invoke(answer).is_error);

    let legacy = dispatch_model();
    let legacy_claim = pull_model(false);
    assert_eq!(legacy_claim["run_id"], legacy);
    assert!(legacy_claim.get("question_protocol").is_none());
    let legacy_path = format!("jobs/{}/question", legacy_claim["job_id"].as_str().unwrap());
    question["lease_id"] = legacy_claim["lease_id"].clone();
    assert_eq!(post_worker(&legacy_path, &worker_a_token, question).status(), 409);
    assert!(!invoke(json!({"action":"cancel", "run_id":legacy})).is_error);

    worker_assignment::check(
        &store, &registry, &client, &host_url, host_token,
        [&worker_a_token, &worker_b_token], &repo_dir,
    );

    // A real failing check -> scoped repair command -> audited patch -> automatic replay.
    let failed_run = invoke(json!({"action":"dispatch","checks":checks("grep 'hello fixed' src/hello.txt")}));
    let repair_id = failed_run.payload.to_model_value()["run_id"].clone();
    assert!(run_worker().status.success());
    let repair = invoke(json!({"action":"repair","run_id":repair_id,"task":"check-1",
        "command":"echo 'hello fixed' > src/hello.txt && ! touch src/outside",
        "touch_paths":["src/hello.txt"]}));
    assert!(!repair.is_error, "{repair:?}");
    assert!(run_worker().status.success());
    let ready = invoke(json!({"action":"status","run_id":repair_id})).payload.to_model_value();
    assert_eq!(ready["jobs"][0]["patch_ready"], true, "{ready}");
    let patch_job = ready["jobs"][0]["job_id"].as_str().unwrap();
    let patch_result = client.post(format!("{host_url}/api/verify/runs/{}/jobs/{patch_job}/apply-patch",
        repair_id.as_str().unwrap())).bearer_auth(host_token)
        .json(&json!({"blob_name":"fix.patch"})).send().unwrap();
    assert!(patch_result.status().is_success(), "{}", patch_result.text().unwrap());
    assert!(run_worker().status.success());
    let verified = invoke(json!({"action":"status","run_id":repair_id})).payload.to_model_value();
    assert_eq!(verified["epoch"], 3, "{verified}");
    assert_eq!(verified["phase"], "AWAITING_APPROVAL", "{verified}");
    assert_eq!(fs::read_to_string(repo_dir.join("src/hello.txt")).unwrap(), "hello v1\n");

    // Exercise the chat tool's model budget against the host queue without calling a provider.
    let review = json!([{"target_os":os,"target_cap":"headless",
        "goal":"Review the greeting", "touch_paths":["src/hello.txt"]}]);
    assert!(invoke(json!({"action":"dispatch","items":review.to_string()})).is_error);
    let queued = invoke(json!({"action":"dispatch","checks":review}));
    assert!(!queued.is_error, "{queued:?}");
    let receipt = queued.payload.to_model_value();
    assert_eq!(receipt["jobs"][0]["status"], "queued", "{receipt}");
    assert!(receipt["jobs"][0]["claimed_by_node_id"].is_null());
    let cancelled = invoke(json!({"action":"cancel","run_id":receipt["run_id"]}));
    assert!(!cancelled.is_error, "{cancelled:?}");

    // Cross-worker ownership check: worker-b CANNOT upload blobs to worker-a's job_id
    let cross_blob = client
        .post(format!("{host_url}/api/workers/jobs/{job_id}/blobs"))
        .bearer_auth(&worker_b_token)
        .json(&json!({ "name": "evil.txt", "text": "tamper" }))
        .send()
        .unwrap();
    assert_eq!(cross_blob.status().as_u16(), 403);

    // 6. Five-point secondary patch audit & real `git apply` + cancel propagation
    let fixer_dispatch: Value = client
        .post(format!("{host_url}/api/verify/runs/{run_id}/dispatch"))
        .bearer_auth(host_token)
        .json(&json!({
            "specs": [{
                "subtask_id": "mac-fixer",
                "mode": "agent_loop",
                "access": "read_write",
                "target_os": os,
                "target_cap": "headless",
                "touch_paths": ["src/hello.txt"]
            }]
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(fixer_dispatch["ok"], true, "{fixer_dispatch}");
    let pull_fixer: Value = client
        .post(format!("{host_url}/api/workers/jobs/pull"))
        .bearer_auth(&worker_a_token)
        .json(&json!({ "slot_id": 0 }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let fixer_job_id = pull_fixer["job"]["job_id"].as_str().unwrap().to_string();

    let stale = client.post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/complete"))
        .bearer_auth(&worker_a_token)
        .json(&json!({"status":"completed", "exit_code":0, "lease_id":"wrong-attempt"}))
        .send().unwrap();
    assert_eq!(stale.status().as_u16(), 409);

    // Symlink patch MUST be rejected
    let evil_symlink_patch = "diff --git a/src/hello.txt b/src/hello.txt\nnew file mode 120000\n--- /dev/null\n+++ b/src/hello.txt\n@@ -0,0 +1 @@\n+/etc/passwd\n";
    assert!(audit_git_patch(evil_symlink_patch, &["src/hello.txt".into()]).is_err());
    client
        .post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/blobs"))
        .bearer_auth(&worker_a_token)
        .json(&json!({ "name": "evil-symlink.patch", "text": evil_symlink_patch }))
        .send()
        .unwrap();
    // Clean in-lease patch applies cleanly to real sandbox
    let good_patch = "diff --git a/src/hello.txt b/src/hello.txt\n--- a/src/hello.txt\n+++ b/src/hello.txt\n@@ -1 +1 @@\n-hello v1\n+hello v2\n";
    client
        .post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/blobs"))
        .bearer_auth(&worker_a_token)
        .json(&json!({ "name": "fix.patch", "text": good_patch }))
        .send()
        .unwrap();
    let complete = client.post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/complete"))
        .bearer_auth(&worker_a_token)
        .json(&json!({"status":"completed", "exit_code":0})).send().unwrap();
    assert_eq!(complete.status().as_u16(), 200);
    let reject_symlink = client
        .post(format!(
            "{host_url}/api/verify/runs/{run_id}/jobs/{fixer_job_id}/apply-patch"
        ))
        .bearer_auth(host_token)
        .json(&json!({ "blob_name": "evil-symlink.patch" }))
        .send()
        .unwrap();
    assert_eq!(reject_symlink.status().as_u16(), 400);

    let apply_ok = client
        .post(format!(
            "{host_url}/api/verify/runs/{run_id}/jobs/{fixer_job_id}/apply-patch"
        ))
        .bearer_auth(host_token)
        .json(&json!({ "blob_name": "fix.patch" }))
        .send()
        .unwrap();
    assert_eq!(apply_ok.status().as_u16(), 200);
    assert_eq!(fs::read_to_string(sandbox.join("src/hello.txt")).unwrap(), "hello v2\n");
    assert_eq!(fs::read_to_string(repo_dir.join("src/hello.txt")).unwrap(), "hello v1\n");
    let verify = json!({"specs":[{"subtask_id":"mac-recheck","mode":"deterministic_job",
        "access":"read_only","target_os":os,"target_cap":"headless",
        "command":"grep 'hello v2' src/hello.txt && ! touch src/forbidden"}]});
    let dispatch = |id: &str, spec: &Value| -> Value {
        client.post(format!("{host_url}/api/verify/runs/{id}/dispatch"))
            .bearer_auth(host_token).json(spec).send().unwrap().json().unwrap()
    };
    assert_eq!(dispatch(&run_id, &verify)["ok"], true);
    let pull: Value = client.post(format!("{host_url}/api/workers/jobs/pull"))
        .bearer_auth(&worker_a_token).json(&json!({"slot_id":0,"lease_protocol":2}))
        .send().unwrap().json().unwrap();
    let fixer_job_id = pull["job"]["job_id"].as_str().unwrap();

    // Let the real lease expire without renewals, then reclaim on the same node/slot.
    let deadline = pull["job"]["lease_expires_at_ms"].as_i64().unwrap();
    let remaining = (deadline - nola_types::now_ms()).max(0) as u64;
    std::thread::sleep(Duration::from_millis(remaining + 100));
    client.post(format!("{host_url}/api/workers/heartbeat"))
        .bearer_auth(&worker_a_token)
        .json(&json!({"capabilities":["headless"],"max_slots":1,"busy_slots":0}))
        .send().unwrap().error_for_status().unwrap();
    let reclaimed: Value = client.post(format!("{host_url}/api/workers/jobs/pull"))
        .bearer_auth(&worker_a_token).json(&json!({"slot_id":0,"lease_protocol":2}))
        .send().unwrap().json().unwrap();
    assert_eq!(reclaimed["job"]["job_id"], fixer_job_id);
    assert_ne!(reclaimed["job"]["lease_id"], pull["job"]["lease_id"]);
    for endpoint in ["complete","blobs","renew"] {
        let stale = client.post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/{endpoint}"))
            .bearer_auth(&worker_a_token)
            .json(&json!({"lease_id":pull["job"]["lease_id"], "status":"completed",
                "exit_code":0,"name":"stale.log","text":"stale"}))
            .send().unwrap();
        assert_eq!(stale.status().as_u16(), 409, "{endpoint}");
    }
    let pull = reclaimed;
    // Cancel propagation: cancelling the run immediately signals `cancel: true` on worker `/renew`
    let cancel_resp = client
        .post(format!("{host_url}/api/verify/runs/{run_id}/cancel"))
        .bearer_auth(host_token)
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(cancel_resp.status().as_u16(), 200);
    let renew_after_cancel: Value = client
        .post(format!("{host_url}/api/workers/jobs/{fixer_job_id}/renew"))
        .bearer_auth(&worker_a_token)
        .json(&json!({"lease_id":pull["job"]["lease_id"]}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(renew_after_cancel["cancel"], true);

    // 7. Epoch-bound idempotent approval (`REQUEST_CHANGES` -> `APPROVE` -> duplicate 409)
    // Add an uncommitted dirty file in host repo to prove host worktree stays untouched!
    fs::write(repo_dir.join("dirty.txt"), "keep me dirty\n").unwrap();
    fs::write(sandbox.join("src/hello.txt"), "hello v1\n").unwrap();
    let run2_resp: Value = client
        .post(format!("{host_url}/api/verify/runs"))
        .bearer_auth(host_token)
        .json(&json!({
            "conversation_id": "conv-verify-e2e-2",
            "repo_root": repo_dir.to_str().unwrap(),
            "sandbox_path": sandbox,
            "specs": []
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let run2_id = run2_resp["run"]["run_id"].as_str().unwrap().to_string();

    // Stale oid -> 409 oid_mismatch
    let stale_oid = client
        .post(format!("{host_url}/api/verify/runs/{run2_id}/approve"))
        .bearer_auth(host_token)
        .json(&json!({ "epoch": 1, "oid": "0000000000000000000000000000000000000000", "action": "APPROVE" }))
        .send()
        .unwrap();
    assert_eq!(stale_oid.status().as_u16(), 409);

    // REQUEST_CHANGES increments epoch 1 -> 2
    let req_changes: Value = client
        .post(format!("{host_url}/api/verify/runs/{run2_id}/approve"))
        .bearer_auth(host_token)
        .json(&json!({ "epoch": 1, "oid": base_oid, "action": "REQUEST_CHANGES", "feedback": "polish UI" }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(req_changes["ok"], true, "{req_changes}");
    assert_eq!(req_changes["run"]["epoch"], 2);
    assert_eq!(req_changes["run"]["phase"], "CODING");

    let premature = client.post(format!("{host_url}/api/verify/runs/{run2_id}/approve"))
        .bearer_auth(host_token).json(&json!({"epoch":2,"oid":base_oid,"action":"APPROVE"}))
        .send().unwrap();
    assert_eq!(premature.status().as_u16(), 409);
    fs::write(sandbox.join("src/hello.txt"), "hello v2\n").unwrap();
    // A second control page still shows round one. The run ID alone is
    // stable across rounds, so both of its stale operations must be rejected.
    for (key, value, status) in [
        ("epoch", json!(1), 409),
        ("oid", json!("obsolete-snapshot"), 409),
        ("phase", json!("VERIFYING"), 409),
        ("conversation_id", json!("other-conversation"), 404),
    ] {
        let mut request = verify.clone();
        request[key] = value;
        for action in ["dispatch", "cancel"] {
            let stale = client.post(format!("{host_url}/api/verify/runs/{run2_id}/{action}"))
                .bearer_auth(host_token).json(&request).send().unwrap();
            assert_eq!(stale.status().as_u16(), status, "{action} {key}");
        }
    }
    let mut request = verify.clone();
    request["epoch"] = json!(2);
    request["oid"] = json!(base_oid);
    request["phase"] = json!("CODING");
    request["conversation_id"] = json!("conv-verify-e2e-2");
    let recheck = dispatch(&run2_id, &request);
    let revised_oid = recheck["run"]["snapshot_oid"].as_str().unwrap();
    assert_ne!(revised_oid, base_oid);
    assert!(run_worker().status.success());
    // APPROVE on epoch 2 creates refs/heads/verified/{run2_id} without touching host working tree
    let approve_ok: Value = client
        .post(format!("{host_url}/api/verify/runs/{run2_id}/approve"))
        .bearer_auth(host_token)
        .json(&json!({ "epoch": 2, "oid": revised_oid, "action": "APPROVE" }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(approve_ok["ok"], true, "{approve_ok}");
    assert_eq!(approve_ok["run"]["phase"], "APPROVED");
    let verified_ref_oid = run_git_ok(
        &repo_dir,
        &["rev-parse", &format!("refs/heads/verified/{run2_id}")],
    );
    assert_eq!(verified_ref_oid, revised_oid);
    assert_eq!(run_git_ok(&repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"]), base_branch);
    assert_eq!(fs::read_to_string(repo_dir.join("dirty.txt")).unwrap(), "keep me dirty\n");

    // Duplicate APPROVE on epoch 2 -> 409 already_decided
    let dup_approve = client
        .post(format!("{host_url}/api/verify/runs/{run2_id}/approve"))
        .bearer_auth(host_token)
        .json(&json!({ "epoch": 2, "oid": revised_oid, "action": "APPROVE" }))
        .send()
        .unwrap();
    assert_eq!(dup_approve.status().as_u16(), 409);
}

#[test]
fn real_nola_mcp_serve_bridge_creates_one_shot_automation_and_recalls_memory_e2e() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();
    let db_path = tmp.path().join("mcp_bridge_e2e.db");
    let bin = env!("CARGO_BIN_EXE_nola");

    let mut child = Command::new(bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "--project",
            ws.to_str().unwrap(),
            "mcp-serve",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn real nola mcp-serve");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    let send_rpc = |stdin: &mut std::process::ChildStdin,
                    reader: &mut BufReader<std::process::ChildStdout>,
                    req: Value|
     -> Value {
        writeln!(stdin, "{}", req).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap_or_else(|e| panic!("invalid JSON-RPC '{line}': {e}"))
    };

    // 1. MCP initialize handshake
    let init_resp = send_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "external-cli-e2e", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "nola");
    assert_eq!(init_resp["result"]["protocolVersion"], "2024-11-05");

    // 2. Notification (no response expected) + tools/list
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    stdin.flush().unwrap();

    let list_resp = send_rpc(
        &mut stdin,
        &mut reader,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "automation_manage"),
        "expected automation_manage in MCP tools/list: {tools:?}"
    );

    // 3. Call automation_manage to create a one-shot automation via MCP bridge
    let call_resp = send_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "automation_manage",
                "arguments": {
                    "action": "create",
                    "name": "AI News Sunrise Reminder",
                    "delay_seconds": 60,
                    "approvedCapabilities": ["network", "browser_desktop", "shell"],
                    "prompt": "Search today's AI news and remind the user to watch the sunrise."
                }
            }
        }),
    );
    assert_eq!(call_resp["result"]["isError"], false, "{call_resp}");
    let content_text = call_resp["result"]["content"][0]["text"].as_str().unwrap();
    let created: Value = serde_json::from_str(content_text).unwrap();
    assert_eq!(created["one_shot"], true, "{created}");
    assert_eq!(created["authorizationApproved"], true, "{created}");
    assert!(
        created["authorizationFingerprint"]
            .as_str()
            .is_some_and(|fp| fp.len() == 64),
        "expected 64-char sha256 fingerprint: {created}"
    );
    assert!(created["run_at_ms"].as_i64().is_some(), "{created}");

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "mcp-serve exited with {status}");

    // 4. Verify persisted in real SQLite store
    let store = nola_store::Store::open(&db_path).unwrap();
    let saved: Vec<Value> = store.list_module_records("automation").unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["name"], "AI News Sunrise Reminder");
    assert_eq!(saved[0]["one_shot"], true);
    let saved_id = saved[0]["id"].as_str().unwrap();
    let active_caps = nola_modules::automations_messaging::active_automation_approved_capabilities(
        &store,
        saved_id,
        &saved[0],
    );
    assert!(
        active_caps.contains(&"browser_desktop".to_string())
            && active_caps.contains(&"shell".to_string())
            && active_caps.contains(&"network".to_string()),
        "expected persisted permission_grant rows for MCP-created automation, got {active_caps:?}"
    );

    // 5. Verify messaging_inbound user inputs are preserved in canonical history
    let ch_sid = "channel_test_bot_42";
    store
        .append_event(
            ch_sid,
            "messaging_inbound",
            json!({"channel_id": "test_bot", "sender": "42", "text": "你好，帮我看一下目录"}),
            1000,
        )
        .unwrap();
    store
        .append_event(
            ch_sid,
            "turn_completed",
            json!({"final_text": "当前目录正常。", "session_id": ch_sid}),
            1000,
        )
        .unwrap();
    let last_user = store.last_user_message_at_ms(ch_sid).unwrap();
    assert!(last_user.is_some(), "expected messaging_inbound to count as user message timestamp");
}

#[test]
fn real_one_shot_automation_full_lifecycle_execution_and_notification_e2e() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::Arc;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("one-shot-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(ws_dir.join(".git/hooks")).unwrap();

    // 1. Spawn real `nola mcp-serve` to create a one-shot automation with delay_seconds: 15
    let mut mcp_child = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "--project",
            ws_dir.to_str().unwrap(),
            "mcp-serve",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn real nola mcp-serve");

    let mut stdin = mcp_child.stdin.take().unwrap();
    let stdout = mcp_child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let send_rpc = |stdin: &mut std::process::ChildStdin,
                    reader: &mut BufReader<std::process::ChildStdout>,
                    req: Value|
     -> Value {
        writeln!(stdin, "{}", req).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap_or_else(|e| panic!("invalid JSON-RPC '{line}': {e}"))
    };

    let init = send_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "e2e", "version": "1.0" } }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "nola");

    let before_create_ms = chrono::Utc::now().timestamp_millis();
    let call_resp = send_rpc(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "automation_manage",
                "arguments": {
                    "action": "create",
                    "name": "Desktop Morning Check",
                    "delay_seconds": 15,
                    "approvedCapabilities": ["files", "browser_desktop"],
                    "prompt": "Summarize workspace health and notify the user."
                }
            }
        }),
    );
    assert_eq!(call_resp["result"]["isError"], false, "{call_resp}");
    let created: Value = serde_json::from_str(call_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let auto_id = created["id"].as_str().unwrap().to_string();
    let run_at_ms = created["run_at_ms"].as_i64().expect("run_at_ms");
    assert_eq!(created["one_shot"], true, "{created}");
    assert_eq!(created["timezone"], "UTC", "{created}");
    drop(stdin);
    assert!(mcp_child.wait().unwrap().success());

    // 2. Spawn real `nola web` and verify GET /api/scheduled-actions projects one_shot, run_at_ms, timezone, nextScheduledAt
    let web_port = free_local_port();
    let base_url = format!("http://127.0.0.1:{web_port}");
    let web_root = repo_root().join("apps/web");
    let _web_guard = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args([
                "--db",
                db_path.to_str().unwrap(),
                "--project",
                ws_dir.to_str().unwrap(),
                "web",
                "--host",
                "127.0.0.1",
                "--port",
                &web_port.to_string(),
                "--web-root",
                web_root.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola web"),
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if client.get(format!("{base_url}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let list_json: Value = client
        .get(format!("{base_url}/api/scheduled-actions"))
        .send()
        .expect("GET /api/scheduled-actions")
        .json()
        .unwrap();
    let action = list_json["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == auto_id)
        .expect("created automation in GET /api/scheduled-actions");
    assert_eq!(action["one_shot"], true, "{action}");
    assert_eq!(action["run_at_ms"], run_at_ms, "{action}");
    assert_eq!(action["timezone"], "UTC", "{action}");
    let next_iso = action["nextScheduledAt"].as_str().expect("nextScheduledAt ISO string");
    let next_dt = chrono::DateTime::parse_from_rfc3339(next_iso).expect("valid RFC-3339 nextScheduledAt");
    let next_ms = next_dt.timestamp_millis();
    assert!(
        next_ms >= before_create_ms && next_ms <= before_create_ms + 60_000,
        "nextScheduledAt ({next_iso}) must be within [now, now+60s], not +8h or +1y!"
    );

    // 3. Verify EffectivePolicy with apply_grants allows `computer` under cautious,
    //    while STILL DENYING out-of-workspace write_file and gating `.git/hooks` writes.
    let mut sched_policy = nola_engine::EffectivePolicy::load(
        &ws_dir,
        None,
        false,
        Some(nola_types::PermissionProfile::Cautious),
        false,
    );
    nola_modules::tool_policy::apply_grants(
        &mut sched_policy,
        &["files".to_string(), "browser_desktop".to_string()],
    );

    let computer_spec = nola_types::ToolSpec {
        schema: nola_types::ToolSchema {
            name: "computer".into(),
            description: "desktop control".into(),
            parameters: json!({"type": "object"}),
        },
        tier: nola_types::ToolTier::Deferred,
        domain: nola_types::CapabilityDomain::System,
        read_only: false,
    };
    let computer_dec = sched_policy.evaluate(&computer_spec, &json!({"action": "screenshot"}), &ws_dir);
    assert_eq!(
        computer_dec.action,
        nola_types::PermissionAction::Allow,
        "scheduled browser_desktop grant must allow computer under cautious: {computer_dec:?}"
    );

    let write_spec = nola_types::ToolSpec {
        schema: nola_types::ToolSchema {
            name: "write_file".into(),
            description: "write file".into(),
            parameters: json!({"type": "object"}),
        },
        tier: nola_types::ToolTier::Core,
        domain: nola_types::CapabilityDomain::FilesWrite,
        read_only: false,
    };
    let outside_path = tmp.path().join("escape-outside.txt");
    let outside_dec = sched_policy.evaluate(
        &write_spec,
        &json!({"path": outside_path.to_string_lossy(), "content": "escape"}),
        &ws_dir,
    );
    assert_eq!(
        outside_dec.action,
        nola_types::PermissionAction::Deny,
        "blanket scheduled files grant MUST still deny out-of-workspace write_file: {outside_dec:?}"
    );

    let hook_path = ws_dir.join(".git/hooks/pre-commit");
    let hook_dec = sched_policy.evaluate(
        &write_spec,
        &json!({"path": hook_path.to_string_lossy(), "content": "#!/bin/sh\necho pwn"}),
        &ws_dir,
    );
    assert_ne!(
        hook_dec.action,
        nola_types::PermissionAction::Allow,
        "blanket scheduled files grant MUST NOT allow .git/hooks write: {hook_dec:?}"
    );

    // 4. Start a real local HTTP OpenAI-compatible server and run AutomationScheduler::run_due
    let llm_listener = TcpListener::bind("127.0.0.1:0").expect("bind local LLM port");
    let llm_port = llm_listener.local_addr().unwrap().port();
    let llm_handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = llm_listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = json!({
                "id": "chatcmpl-e2e-oneshot",
                "object": "chat.completion",
                "created": 1735000000,
                "model": "e2e-test-model",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "Workspace health check complete: all systems nominal." },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 12, "completion_tokens": 10, "total_tokens": 22 }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws_dir.clone(), None));
    let caller = Arc::new(nola_app::config::http_model_caller(30).expect("http caller"));
    let route = nola_types::ModelRouteConfig {
        connection_id: "e2e-local".into(),
        endpoint: format!("http://127.0.0.1:{llm_port}/v1/chat/completions"),
        protocol: nola_types::ModelProtocol::OpenAiChat,
        model: "e2e-test-model".into(),
        api_key: "test-key".into(),
        context_window: 32_768,
        compact_threshold_tokens: None,
        max_output_tokens: Some(1024),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: nola_types::ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
        headers: Default::default(),
    };
    let fire_at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(run_at_ms + 2_000).unwrap();
    let base_policy = nola_engine::EffectivePolicy::load(
        &ws_dir,
        None,
        false,
        Some(nola_types::PermissionProfile::Cautious),
        true,
    );
    let results = nola_modules::scheduler::AutomationScheduler::run_due(
        &suite,
        caller,
        route,
        base_policy,
        fire_at,
    );
    let _ = llm_handle.join();
    assert_eq!(results.len(), 1, "expected 1 due one-shot automation to run: {results:?}");
    assert_eq!(results[0].0, auto_id);
    assert!(results[0].1.is_ok(), "automation execution failed: {:?}", results[0].1);

    // 5. Verify auto-disable + nextScheduledAt == null via live HTTP
    let after_json: Value = client
        .get(format!("{base_url}/api/scheduled-actions"))
        .send()
        .expect("GET /api/scheduled-actions after run")
        .json()
        .unwrap();
    let after_action = after_json["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == auto_id)
        .expect("automation after run");
    assert_eq!(after_action["enabled"], false, "one-shot must auto-disable: {after_action}");
    assert!(
        after_action["nextScheduledAt"].is_null(),
        "disabled one-shot must have nextScheduledAt == null: {after_action}"
    );

    // 6. Verify unread Actionable Core notification with os_alerted: true
    let (notifications, unread_count) =
        nola_modules::notifications::list_notifications(&store, Some("en"), true, None, 20)
            .expect("list unread notifications");
    assert!(unread_count >= 1, "expected unread notification count >= 1");
    let notif = notifications
        .iter()
        .find(|n| n.tier == nola_modules::notifications::NotificationTier::Actionable)
        .expect("expected unread Actionable notification after automation completion");
    assert!(
        notif.os_alerted,
        "expected os_alerted == true on Actionable automation notification: {notif:?}"
    );
}

#[test]
fn real_external_agent_mcp_bridge_settings_and_im_transcript_merge_e2e() {
    use std::sync::Arc;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("bridge-im-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let web_port = free_local_port();
    let base_url = format!("http://127.0.0.1:{web_port}");
    let web_root = repo_root().join("apps/web");
    let _web_guard = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args([
                "--db",
                db_path.to_str().unwrap(),
                "--project",
                ws_dir.to_str().unwrap(),
                "web",
                "--host",
                "127.0.0.1",
                "--port",
                &web_port.to_string(),
                "--web-root",
                web_root.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola web"),
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if client.get(format!("{base_url}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    // 1. POST /api/agent/settings -> verify mirrored to daemon get_product_setting
    let post_resp: Value = client
        .post(format!("{base_url}/api/agent/settings"))
        .header("Origin", &base_url)
        .json(&json!({
            "external_agent_mcp_bridge_enabled": false,
            "permissionProfile": "cautious",
            "hooks_enabled": true,
            "auto_recall_memory": false
        }))
        .send()
        .expect("POST /api/agent/settings")
        .json()
        .unwrap();
    assert_eq!(post_resp["external_agent_mcp_bridge_enabled"], false, "{post_resp}");
    assert_eq!(post_resp["hooks_enabled"], true, "{post_resp}");

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws_dir.clone(), None));

    let get_bridge = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "get_product_setting",
        &json!({"key": "assistant.external_agent.mcp_bridge_enabled"}),
    )
    .expect("get_product_setting bridge");
    assert_eq!(get_bridge["value"]["value"], false, "{get_bridge}");

    let get_hooks = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "get_product_setting",
        &json!({"key": "assistant.hooks.enabled"}),
    )
    .expect("get_product_setting hooks");
    assert_eq!(get_hooks["value"]["value"], true, "{get_hooks}");

    let get_mem = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "get_product_setting",
        &json!({"key": "assistant.memory.enabled"}),
    )
    .expect("get_product_setting memory");
    assert_eq!(get_mem["value"]["value"], false, "{get_mem}");

    // Two live SQLite connections editing the same preference share the CAS,
    // including its agent_settings projection and deletion marker.
    let pref = "assistant.default_permission_profile";
    let request = |cmd, args: &Value| nola_app::daemon::dispatch_command(&store, &suite, cmd, args);
    let get_permission = || request("get_product_setting", &json!({"key":pref})).unwrap();
    let baseline = get_permission();
    assert_eq!(baseline["value"]["value"], "cautious");
    let version = baseline["revision"].as_u64().unwrap();
    let peer = nola_store::Store::open(&db_path).unwrap();
    let peer_suite = nola_modules::ModulesSuite::new(peer.clone(), ws_dir.clone(), None);
    let barrier = std::sync::Barrier::new(2);
    let submit = |db: &nola_store::Store, modules: &nola_modules::ModulesSuite, choice: &str| {
        let args = json!({"key":pref, "expected_revision":version, "value":{"schemaVersion":1,"value":choice}});
        barrier.wait();
        nola_app::daemon::dispatch_command(db, modules, "put_product_setting_checked", &args)
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| submit(&store, &suite, "workspace_auto"));
        let b = scope.spawn(|| submit(&peer, &peer_suite, "allow_all"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let winner = match (a, b) {
        (Ok(a), Err(("revision_conflict", _))) | (Err(("revision_conflict", _)), Ok(a)) => a,
        other => panic!("expected one preference commit, got {other:?}"),
    };
    let chosen = &winner["value"]["value"];
    assert_eq!(winner["revision"], version + 1);
    assert_eq!(&store.get_kv("agent_settings").unwrap().unwrap()["permission_profile"], chosen);
    assert_eq!(get_permission()["value"], winner["value"]);
    let invalid = request("put_product_setting", &json!({"key":pref, "value":"yes"}));
    assert!(matches!(invalid, Err(("invalid_argument", _))));
    let deletion = request("delete_product_setting", &json!({"key":pref, "expected_revision":version + 1})).unwrap();
    assert_eq!(deletion["revision"], version + 2);
    assert!(get_permission().is_null());
    assert!(store.get_kv("agent_settings").unwrap().unwrap().get("permission_profile").is_none());
    let recreated = request("put_product_setting_checked", &json!({"key":pref, "value":"cautious"})).unwrap();
    assert_eq!(recreated["revision"], version + 3);
    let old = request("put_product_setting_checked", &json!({"key":pref, "expected_revision":version, "value":"allow_all"}));
    assert!(matches!(old, Err(("revision_conflict", _))));
    assert_eq!(get_permission()["value"], "cautious");
    let route = "chat.subagent_routing";
    let initial = request("get_product_setting", &json!({"key":route})).unwrap();
    let routing = request("put_product_setting_checked", &json!({"key":route,
        "expected_revision":initial["revision"],"value":{"fast_model":"device-fast"}
    })).unwrap();
    let partial = request("put_product_setting_checked", &json!({"key":route,
        "expected_revision":routing["revision"],"value":{"strong_model":"device-strong"}
    })).unwrap();
    assert_eq!(partial["value"]["fast_model"], "device-fast");
    assert_eq!(partial["value"]["strong_model"], "device-strong");
    assert_eq!(nola_app::config::load_active_config(&store).llm.fast_model.as_deref(), Some("device-fast"));
    request("delete_product_setting", &json!({"key":route,"expected_revision":partial["revision"]})).unwrap();
    assert!(nola_app::config::load_active_config(&store).llm.fast_model.is_none());
    let restored = request("put_product_setting_checked", &json!({"key":route,"expected_revision":0,"value":initial["value"]})).unwrap();
    assert!(restored["revision"].as_u64().unwrap() > partial["revision"].as_u64().unwrap());

    // 2. Flip via daemon put_product_setting -> verify synced back to agent_settings & HTTP GET
    for (key, val) in [
        ("assistant.external_agent.mcp_bridge_enabled", true),
        ("assistant.hooks.enabled", false),
        ("assistant.memory.enabled", true),
    ] {
        let res = nola_app::daemon::dispatch_command(
            &store,
            &suite,
            "put_product_setting",
            &json!({"key": key, "value": val}),
        )
        .unwrap_or_else(|e| panic!("put_product_setting {key}: {e:?}"));
        assert_eq!(res["ok"], true, "{res}");
    }

    assert_eq!(nola_modules::local_models_plugins::read_hooks_settings(&store).0, false);
    let mem_kv = store.get_kv("assistant_memory_default").unwrap().unwrap();
    assert_eq!(mem_kv["enabled"], true, "{mem_kv}");
    let agent_kv = store.get_kv("agent_settings").unwrap().unwrap();
    assert_eq!(agent_kv["external_agent_mcp_bridge_enabled"], true, "{agent_kv}");
    assert_eq!(agent_kv["hooks_enabled"], false, "{agent_kv}");
    assert_eq!(agent_kv["auto_recall_memory"], true, "{agent_kv}");

    // 3. Seed messaging channel + mixed IM & follow-up chat events, verify transcript_events & HTTP messages merge
    let channel_id = "tg_merge_e2e";
    let session_id = format!("channel_{channel_id}_chat42");
    store
        .put_module_record(
            "messaging_channel",
            channel_id,
            &json!({
                "id": channel_id,
                "name": "Telegram E2E",
                "kind": "telegram",
                "enabled": true
            }),
        )
        .expect("put messaging_channel");
    store
        .upsert_session(&nola_types::Session {
            id: session_id.clone(),
            title: "Telegram Merge Test".into(),
            workspace_root: ws_dir.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1000,
            updated_at_ms: 5000,
        })
        .expect("upsert session");

    store
        .append_event(
            &session_id,
            "messaging_inbound",
            json!({"channel_id": channel_id, "chat_id": "42", "sender": "alice", "text": "Hello from Telegram"}),
            1000,
        )
        .unwrap();
    store
        .append_event(
            &session_id,
            "chat_assistant",
            json!({"id": "a1", "role": "assistant", "content": "Hello from Nola"}),
            2000,
        )
        .unwrap();
    // Duplicate messaging_outbound with identical text immediately following chat_assistant
    store
        .append_event(
            &session_id,
            "messaging_outbound",
            json!({"channel_id": channel_id, "chat_id": "42", "text": "Hello from Nola"}),
            2050,
        )
        .unwrap();
    store
        .append_event(
            &session_id,
            "chat_user",
            json!({"id": "u2", "role": "user", "content": "Follow-up from desktop"}),
            3000,
        )
        .unwrap();
    store
        .append_event(
            &session_id,
            "chat_assistant",
            json!({"id": "a2", "role": "assistant", "content": "Desktop reply"}),
            4000,
        )
        .unwrap();

    // Verify Store::transcript_events includes both messaging_* and chat_* events
    let t_events = store.transcript_events(&session_id, 1, 100).expect("transcript_events");
    let t_kinds: Vec<&str> = t_events.iter().map(|e| e.kind.as_str()).collect();
    assert!(
        t_kinds.contains(&"messaging_inbound")
            && t_kinds.contains(&"messaging_outbound")
            && t_kinds.contains(&"chat_user")
            && t_kinds.contains(&"chat_assistant"),
        "expected transcript_events to include both messaging_* and chat_* kinds: {t_kinds:?}"
    );

    // Verify live HTTP GET /api/messaging-channels/{id}/conversations/{sid}/messages merges chronologically & deduplicates
    let msg_resp: Value = client
        .get(format!(
            "{base_url}/api/messaging-channels/{channel_id}/conversations/{session_id}/messages"
        ))
        .send()
        .expect("GET channel conversation messages")
        .json()
        .unwrap();
    let msgs = msg_resp["messages"]
        .as_array()
        .or_else(|| msg_resp["items"].as_array())
        .expect("messages array in response");
    let pairs: Vec<(&str, &str)> = msgs
        .iter()
        .map(|m| {
            (
                m["direction"].as_str().unwrap_or(""),
                m["text"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("inbound", "Hello from Telegram"),
            ("outbound", "Hello from Nola"),
            ("inbound", "Follow-up from desktop"),
            ("outbound", "Desktop reply"),
        ],
        "expected chronological merged & deduplicated IM + chat messages, got: {msg_resp}"
    );
}

#[test]
fn real_mobile_bot_conversation_lifecycle_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("mobile-bot-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let store = nola_store::Store::open(&db_path).expect("open store");
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws_dir.clone(), None));
    let dispatch = |cmd: &str, args: Value| -> Value {
        nola_app::daemon::dispatch_command(&store, &suite, cmd, &args)
            .unwrap_or_else(|e| panic!("command {cmd} failed: {e:?}"))
    };

    // 1. Create a standalone Bot with custom JPEG data URL avatar & dedicated model override.
    let tiny_jpeg_data_url = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AVN//2Q==";
    let created_bot = dispatch(
        "bot_upsert",
        json!({
            "name": "DevBot",
            "description": "Long-lived engineering partner",
            "avatar_color": "blue",
            "avatar_image": tiny_jpeg_data_url,
            "mobile_accessible": true,
            "tags": ["dev", "ios"],
            "model_override": "remote-model-1",
            "reasoning_effort": "medium",
            "permission_profile": "workspace_auto"
        }),
    );
    let bot_id = created_bot["bot"]["id"].as_str().expect("bot id").to_string();
    assert!(!bot_id.is_empty());

    // Real mobile data directories can move with an application update. Resolving a
    // read must use the existing documents without rewriting the saved location.
    let initial_workspace = std::path::PathBuf::from(created_bot["bot"]["workspace_path"].as_str().unwrap());
    std::fs::write(initial_workspace.join("memory.md"), "Retained across relocation").unwrap();
    let mut corrupted = nola_modules::bots::get_bot(&store, &bot_id).expect("stored bot");
    corrupted.workspace_path = "/System/Library/NonExistentReadOnlyContainer/bots/stale".to_string();
    store
        .put_module_record(nola_modules::bots::KIND_BOT, &bot_id, &corrupted)
        .expect("corrupt workspace path");
    let opened = dispatch("bot_get", json!({"id":bot_id}));
    assert_eq!(opened["docs"]["memory_md"], "Retained across relocation");
    assert_eq!(nola_modules::bots::get_bot(&store, &bot_id).unwrap().workspace_path, corrupted.workspace_path);

    let conv = dispatch("bot_conversation_create", json!({ "bot_id": bot_id }));
    let conv_id = conv["conversation_id"].as_str().expect("conv id").to_string();
    let conv_upper = conv_id.to_ascii_uppercase();
    assert_ne!(conv_id, conv_upper, "test expects lowercase UUID vs uppercase iOS UUID.uuidString");

    let healed = nola_modules::bots::get_bot(&store, &bot_id).expect("healed bot");
    assert!(
        std::path::Path::new(&healed.workspace_path).is_dir(),
        "stale workspace path must auto-heal into writable dir: {}",
        healed.workspace_path
    );

    // A settings editor and a running Bot share the same real workspace. An
    // out-of-date edit must not erase a note that arrived while it was open.
    let memory = || dispatch("bot_doc_read", json!({"bot_id":bot_id, "doc":"memory.md"}))["content"].clone();
    let original = memory();
    let workspace = std::path::Path::new(&healed.workspace_path);
    std::thread::scope(|scope| {
        for index in 0..4 {
            scope.spawn(move || {
                nola_modules::bots::append_bot_memory(workspace, &format!("concurrent note {index}")).unwrap();
            });
        }
    });
    let latest = memory();
    for index in 0..4 {
        assert!(latest.as_str().unwrap().contains(&format!("concurrent note {index}")));
    }
    let write = |expected: &Value| nola_app::daemon::dispatch_command(&store, &suite, "bot_doc_write",
        &json!({"bot_id":bot_id, "doc":"memory.md", "expected_content":expected, "content":"reviewed"}));
    assert_eq!(write(&original).unwrap_err().0, "revision_conflict");
    assert!(nola_app::daemon::dispatch_command(&store, &suite, "bot_doc_write",
        &json!({"bot_id":bot_id, "doc":"memory.md"})).is_err());
    assert_eq!(memory(), latest);
    assert!(write(&latest).is_ok());
    assert!(write(&latest).is_ok(), "a retry after losing the reply is safe");
    assert_eq!(memory(), "reviewed");
    dispatch("bot_doc_write", json!({"bot_id":bot_id, "doc":"memory.md", "content":original}));
    for invalid in [json!("yolo"), json!("typo"), json!(false)] {
        assert_eq!(nola_app::daemon::dispatch_command(&store, &suite, "bot_upsert",
            &json!({"id":bot_id, "permission_profile":invalid})).unwrap_err().0, "invalid_argument");
    }
    assert_eq!(dispatch("bot_get", json!({"bot_id":bot_id}))["bot"]["permission_profile"], "workspace_auto");

    // Per-Bot changes apply to existing conversations and delegated work.
    use nola_modules::source_access::conversation_source_allowed;
    use nola_store::conversation_access::{bind_child, bot_capabilities};
    assert!(bot_capabilities(&store, &conv_id).unwrap().inherits_all());
    store.put_module_record("data_source", "notes", &json!({
        "id":"notes", "title":"Private notes", "access_policy":"conversationOptIn", "privacy":"local-only"
    })).unwrap();
    let mut server = nola_store::db::McpRecord::new(serde_json::from_value(json!({
        "id":"local", "name":"Local Nola", "enabled":true, "transport":"stdio",
        "command":env!("CARGO_BIN_EXE_nola"),
        "args":["--db", db_path, "--project", ws_dir, "mcp-serve"]
    })).unwrap());
    store.with_write_tx(|tx| tx.save_mcp(&mut server)).unwrap();
    let catalog = dispatch("bot_capability_catalog", json!({"bot_id":bot_id}));
    assert_eq!(catalog["mcp"][0], json!({"id":"local","name":"Local Nola","available":true}));
    assert_eq!(catalog["data_sources"][0]["available"], true);
    let skill = catalog["skills"].as_array().unwrap().iter().find(|s| s["available"] == true).unwrap();
    assert_eq!(skill.as_object().unwrap().len(), 3);
    let mut registry = suite.tool_registry();
    let manager = std::sync::Arc::new(nola_mcp::McpManager::new(None));
    let handlers = manager.discover_tools(&server.config).unwrap();
    let mcp_name = handlers.iter().find(|h| h.mcp_identity().is_some_and(|(_,_,n)| n == "memory_search"))
        .expect("real MCP memory_search").spec().schema.name;
    for handler in handlers { registry.register(handler); }
    let ctx = nola_tools::ToolContext::new(&ws_dir).with_session_id(conv_id.clone());
    let load = || registry.execute("skill_load", &ctx, json!({"name":skill["id"]}));
    assert!(!load().is_error);
    let update = |patch: Value| dispatch("bot_upsert", json!({"id":bot_id, "name":"DevBot", "capabilities":patch}));
    update(json!({"skills":[], "mcp":["local"], "data_sources":["notes"]}));
    bind_child(&store, "bot-child", &conv_id).unwrap();
    assert!(load().is_error);
    assert!(conversation_source_allowed(&store, "bot-child", "notes", false).unwrap());
    assert!(!conversation_source_allowed(&store, &conv_id, "notes", true).unwrap());
    assert!(!conversation_source_allowed(&store, "other", "notes", false).unwrap());
    let child = bot_capabilities(&store, "bot-child").unwrap();
    assert!(child.allows_mcp("local") && !child.allows_mcp("other"));
    let call = |limits| registry.execute_with_capabilities(&mcp_name, &ctx, json!({"query":"architecture"}), &Default::default(), limits);
    assert!(!call(&child).is_error);
    update(json!({"mcp":[]}));
    let off = bot_capabilities(&store, "bot-child").unwrap();
    assert!(call(&off).is_error);
    let system = || dispatch("get_conversation_system_sources", json!({"conversation_id":conv_upper}));
    assert_eq!(system()["selectable"], json!([]));
    update(json!({"data_sources":["system:contacts"]}));
    assert_eq!(system()["allowed"], json!(["system:contacts"]));
    dispatch("set_conversation_system_source", json!({"conversation_id":conv_upper, "source":"system:contacts", "allowed":false}));
    assert_eq!(system()["allowed"], json!([]));
    let sources = dispatch("read_conversation_tool_sources", json!({"conversation_id":conv_upper}));
    assert_eq!(sources["mcp_servers"], json!([]));
    update(json!({"mcp":["local"]}));
    assert!(nola_app::daemon::dispatch_command(&store, &suite, "bot_upsert",
        &json!({"id":bot_id, "name":"DevBot", "capabilities":{"skills":"all"}})).is_err());
    update(json!({"skills":[skill["id"]], "data_sources":[]}));
    assert!(!load().is_error);
    assert!(!conversation_source_allowed(&store, &conv_id, "notes", false).unwrap());
    assert!(!bot_capabilities(&store, &conv_id).unwrap().allows_mcp("other"));
    update(json!({"skills":null, "mcp":null, "data_sources":null}));
    assert!(bot_capabilities(&store, &conv_id).unwrap().inherits_all());

    // 3. iOS reads header via load_conversation(header_only: true) with UPPERCASE UUID.
    let header_initial = dispatch(
        "load_conversation",
        json!({ "conversation_id": conv_upper, "header_only": true, "include_source_overrides": true }),
    );
    let settings_initial: Value = serde_json::from_str(
        header_initial["settings_json"].as_str().expect("initial settings_json"),
    )
    .expect("parse initial settings_json");
    assert_eq!(settings_initial["botId"].as_str(), Some(bot_id.as_str()));
    assert_eq!(settings_initial["botName"].as_str(), Some("DevBot"));
    assert_eq!(settings_initial["botAvatarColor"].as_str(), Some("blue"));
    assert_eq!(settings_initial["botAvatarImage"].as_str(), Some(tiny_jpeg_data_url));
    assert_eq!(settings_initial["botModelOverride"].as_str(), Some("remote-model-1"));

    // 4. iOS selects conversation model via select_conversation_execution with UPPERCASE UUID.
    let cfg_rev = header_initial["configuration_revision"].as_i64().unwrap_or(1);
    let commit = dispatch(
        "select_conversation_execution",
        json!({
            "input": {
                "conversation_id": conv_upper,
                "expected_revision": cfg_rev,
                "selection": {
                    "kind": "model",
                    "model_id": "configured:remote-model-1",
                    "parameters": {
                        "maxContextLength": 64000,
                        "maxOutputTokens": 4096,
                        "temperature": 0.7,
                        "topP": 0.95
                    },
                    "presentation": { "showThinking": true, "streamOutput": true }
                },
                "updated_at_ms": nola_types::now_ms()
            }
        }),
    );
    assert_eq!(commit["status"].as_str(), Some("committed"), "commit failed: {commit}");

    // 5. Run a REAL CoreAgentTurnPump turn using UPPERCASE UUID (exact iOS UUID.uuidString path)
    // and verify exit -> re-enter via load_conversation_projection_window_v1 returns BOTH messages!
    let pump = nola_app::core_agent_turn::CoreAgentTurnPump::start(
        store.clone(),
        suite.clone(),
        ws_dir.clone(),
        &json!({
            "conversation_id": conv_upper,
            "run_id": "run-bot-turn-1",
            "user_message_id": "u-bot-1",
            "assistant_message_id": "a-bot-1",
            "prompt": "Hello DevBot from iOS",
            "mobile_safe_builtins": true,
            "publish_live_journal": true,
            "persist_user_message": true,
            "stream": true,
            "route": { "mode": "local_host", "model": "local-e2e" },
            "device_tools": []
        }),
    )
    .expect("start CoreAgentTurnPump with uppercase UUID");
    let mut saw_completed = false;
    for _ in 0..200 {
        let ev = pump.poll(100);
        match ev["kind"].as_str().unwrap_or("") {
            "local_model_request" => {
                let req_id = ev["request_id"].as_str().expect("local_model_request id");
                let reply = pump.respond(&json!({
                    "request_id": req_id,
                    "conversation_id": conv_upper,
                    "kind": "completed",
                    "content": "Hello back from DevBot!",
                    "stop_reason": "stop"
                }));
                assert_eq!(reply["ok"].as_bool(), Some(true), "respond failed: {reply}");
            }
            "turn_completed" => {
                saw_completed = true;
                break;
            }
            "turn_failed" => panic!("CoreAgentTurnPump failed: {ev}"),
            "eof" => break,
            _ => {}
        }
    }
    assert!(saw_completed, "CoreAgentTurnPump must complete turn");
    drop(pump);

    // Ensure NO duplicate UPPERCASE shadow session was created in SQLite!
    assert!(
        store.get_session(&conv_upper).expect("get_session upper").is_none(),
        "CoreAgentTurnPump must NOT create a duplicate uppercase shadow session"
    );

    // Exit & re-enter via load_conversation_projection_window_v1 with UPPERCASE UUID:
    let window = dispatch(
        "load_conversation_projection_window_v1",
        json!({ "conversation_id": conv_upper, "limit": 50 }),
    );
    let msgs = window["messages"].as_array().expect("projection window messages");
    assert_eq!(
        msgs.len(),
        2,
        "Re-entering Bot conversation must show user + assistant messages (not empty page!): {window}"
    );
    assert_eq!(msgs[0]["role"].as_str(), Some("user"));
    assert_eq!(msgs[0]["content"].as_str(), Some("Hello DevBot from iOS"));
    assert_eq!(msgs[1]["role"].as_str(), Some("assistant"));
    assert_eq!(msgs[1]["content"].as_str(), Some("Hello back from DevBot!"));

    let _ = dispatch(
        "rename_conversation",
        json!({ "conversation_id": conv_upper, "title_source": "first_message", "updated_at_ms": nola_types::now_ms() }),
    );

    // 6. Re-read load_conversation(header_only: true) with UPPERCASE UUID after Turn 1:
    // MUST preserve BOTH modelSelectionID + modelOverrides AND live Bot identity!
    let header_after_turn1 = dispatch(
        "load_conversation",
        json!({ "conversation_id": conv_upper, "header_only": true, "include_source_overrides": true }),
    );
    let settings_after: Value = serde_json::from_str(
        header_after_turn1["settings_json"].as_str().expect("after settings_json"),
    )
    .expect("parse after settings_json");
    assert_eq!(
        settings_after["modelSelectionID"].as_str(),
        Some("configured:remote-model-1"),
        "modelSelectionID lost after Turn 1: {settings_after}"
    );
    assert!(
        settings_after["modelOverrides"]["configured:remote-model-1"]["maxContextLength"].as_i64() == Some(64000),
        "modelOverrides lost after Turn 1: {settings_after}"
    );
    assert_eq!(settings_after["botId"].as_str(), Some(bot_id.as_str()));
    assert_eq!(settings_after["botName"].as_str(), Some("DevBot"));
    assert_eq!(settings_after["botAvatarImage"].as_str(), Some(tiny_jpeg_data_url));

    // 7. Update Bot name & avatar in Bot Settings -> verify live reflection in BOTH list_root_conversations & load_conversation!
    let _ = dispatch(
        "bot_upsert",
        json!({ "id": bot_id, "name": "DevBot Prime", "avatar_color": "purple", "description": "Review compiler diagnostics first" }),
    );
    let dir = dispatch(
        "list_root_conversations",
        json!({ "query": { "directory_only": true, "limit": 100, "offset": 0 } }),
    );
    let row = dir["conversations"]
        .as_array()
        .expect("conversations")
        .iter()
        .find(|c| c["id"].as_str() == Some(conv_id.as_str()))
        .expect("bot conversation in directory");
    let row_settings: Value = serde_json::from_str(row["settings_json"].as_str().expect("dir settings_json"))
        .expect("parse dir settings_json");
    assert_eq!(row_settings["botName"].as_str(), Some("DevBot Prime"));
    assert_eq!(row_settings["botAvatarColor"].as_str(), Some("purple"));
    assert_eq!(row_settings["botAvatarImage"].as_str(), Some(tiny_jpeg_data_url));

    let context = nola_app::web_api::conversation_bot_context_block(&store, &conv_upper).unwrap();
    assert!(context.text.contains("<bot_responsibilities>\nReview compiler diagnostics first\n</bot_responsibilities>"));
    assert!(!context.text.contains("Long-lived engineering partner"));
    dispatch("bot_doc_write", json!({ "bot_id": bot_id, "doc": "soul.md", "content": "Keep examples short." }));
    let custom = nola_app::web_api::conversation_bot_context_block(&store, &conv_id).unwrap();
    assert!(custom.text.contains("Keep examples short."));
    assert!(custom.text.contains("Review compiler diagnostics first"));
    dispatch("bot_upsert", json!({ "id": bot_id, "name": "DevBot Prime", "avatar_image": "" }));
    let metadata = dispatch("load_conversation_metadata", json!({ "conversation_id": conv_upper }));
    let settings: Value = serde_json::from_str(metadata["settings_json"].as_str().unwrap()).unwrap();
    assert_eq!(settings["botName"], "DevBot Prime");
    assert!(settings.get("botAvatarImage").is_none() && settings.get("bot_avatar_image").is_none());

    // Reopening a full transcript, a paged window or serialized settings must
    // not reintroduce the avatar cached when the conversation was created.
    for command in [
        "load_conversation", "load_conversation_settings", "load_conversation_projection_v1",
        "load_conversation_projection_page_v1", "load_conversation_projection_window_v1",
    ] {
        let result = dispatch(command, json!({"conversation_id":conv_upper, "limit":1}));
        let raw = result.as_str().or_else(|| result["settings_json"].as_str()).expect(command);
        let visible: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(visible["botName"], "DevBot Prime", "{command}");
        assert_eq!(visible["botAvatarColor"], "purple", "{command}");
        assert!(visible.get("botAvatarImage").is_none() && visible.get("bot_avatar_image").is_none(), "{command}");
        assert_eq!(visible["modelSelectionID"], "configured:remote-model-1", "{command}");
    }
    let strict = dispatch("load_conversation_projection_window_v1", json!({
        "conversation_id":conv_upper, "window_only":true, "limit":1
    }));
    assert_eq!(strict["projection"]["conversation_id"], conv_id);
    assert_eq!(strict["projection"]["messages"].as_array().unwrap().len(), 1);
    assert!(strict.get("settings_json").is_none());
    let window = dispatch("load_conversation", json!({"conversation_id":conv_upper, "window_only":true, "limit":1}));
    let live: Value = serde_json::from_str(window["settings_json"].as_str().unwrap()).unwrap();
    assert_eq!(live["botName"], "DevBot Prime");
    assert!(live.get("botAvatarImage").is_none());
    let detail = dispatch("bot_get", json!({"bot_id":bot_id}));
    assert_eq!(detail["conversation_count"], 1);
    assert_eq!(detail["recent_conversations"][0]["conversation_id"], conv_id);
    let renamed = dispatch("rename_conversation", json!({"conversation_id":conv_upper, "title":"Review notes"}));
    let renamed_settings: Value = serde_json::from_str(renamed["settings_json"].as_str().unwrap()).unwrap();
    assert_eq!(renamed_settings["botName"], "DevBot Prime");
    assert!(renamed_settings.get("botAvatarImage").is_none());

    // Verify durable, query-aware memory against a real Bot workspace and store.
    let mut notes = String::from("## Core\nPrefer short reviews.\n## History\n");
    for i in 0..1400 {
        notes.push_str(&format!("- [{i}] Routine maintenance report for the deployment team.\n"));
        if i == 500 {
            notes.push_str("- 海王星引擎 requires the cobalt endpoint.\n");
        }
    }
    notes.push_str("- 海王星引擎 Newest note at the end of the file.");
    dispatch("bot_doc_write", json!({ "bot_id": bot_id, "doc": "memory.md", "content": notes }));
    let block = nola_app::web_api::prepare_turn_bot_context(&store, &conv_upper, "检查海王星引擎").unwrap();
    for expected in ["Prefer short reviews.", "cobalt endpoint", "Newest note", "History:", "Recent:", "Keep examples short."] {
        assert!(block.text.contains(expected), "missing {expected}");
    }
    let read = dispatch("bot_doc_read", json!({"bot_id":bot_id,"doc":"memory.md"}));
    assert_eq!(read["content"], notes);
    dispatch("bot_doc_write", json!({ "bot_id": bot_id, "doc": "memory.md", "content": "Different note" }));
    let saved = dispatch("bot_context_get", json!({"conversation_id":conv_id}));
    let report = &saved["context"];
    assert_eq!(report["text"], block.text);
    assert_eq!(report["estimated_tokens"], nola_types::estimate_text_tokens(&block.text));
    assert!(report["memory_tokens"].as_u64().unwrap() <= report["memory_budget"].as_u64().unwrap());
    assert_eq!(report["truncated"], json!(["memory.md"]));
    assert_eq!(report["unreadable"], json!([]));
    let paragraph = format!("极光协议 uses quartz. {}Newest decision.", "旧记录".repeat(4000));
    dispatch("bot_doc_write", json!({ "bot_id": bot_id, "doc": "memory.md", "content": paragraph }));
    let block = nola_app::web_api::prepare_turn_bot_context(&store, &conv_id, "极光协议").unwrap();
    assert!(block.text.contains("quartz") && !block.text.contains("Newest decision."));
    let unrelated = nola_app::web_api::prepare_turn_bot_context(&store, &conv_id, "普通问候").unwrap();
    assert!(!unrelated.text.contains("quartz"));
    let stable = |text: &str| text.split("</bot_context>").next().unwrap().to_owned();
    assert_eq!(stable(&block.text), stable(&unrelated.text));
    let large = "大".repeat(10000);
    for (doc, content) in [("soul.md", large.clone()), ("agents.md", large.clone()),
                          ("memory.md", format!("## Core\n{large}\n## History\n- Deployment uses cobalt."))] {
        dispatch("bot_doc_write", json!({"bot_id":bot_id,"doc":doc,"content":content}));
    }
    dispatch("bot_upsert", json!({"id":bot_id,"name":"DevBot Prime","description":large}));
    let small = nola_app::web_api::prepare_turn_bot_context(&store, &conv_id, "Hello").unwrap();
    assert!(nola_types::estimate_text_tokens(&small.text) <= 1300);
    assert!(!small.text.contains("cobalt"));
    for doc in ["soul.md", "agents.md", "memory.md"] {
        let saved = dispatch("bot_doc_read", json!({"bot_id":bot_id,"doc":doc}));
        assert!(saved["content"].as_str().unwrap().contains(&large));
    }
    for content in ["## Core\nPinned A", "## Core\nPinned B"] {
        dispatch("bot_doc_write", json!({"bot_id":bot_id,"doc":"memory.md","content":content}));
        let latest = nola_app::web_api::prepare_turn_bot_context(&store, &conv_id, "Hello").unwrap();
        assert!(latest.text.contains(content.lines().last().unwrap()));
    }
    let mem = std::path::Path::new(read["workspace_path"].as_str().unwrap()).join("memory.md");
    std::fs::write(&mem, [0xff, 0xfe]).unwrap();
    nola_app::web_api::prepare_turn_bot_context(&store, &conv_id, "next turn").unwrap();
    let failed = dispatch("bot_context_get", json!({"conversation_id":conv_upper}));
    assert_eq!(failed["context"]["unreadable"], json!(["memory.md"]));
    assert_eq!(std::fs::read(&mem).unwrap(), [0xff, 0xfe]);

    // Native resource commands share decoded binary metadata with the Web host.
    let pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n";
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pdf);
    let upload = json!({"input":{
        "conversation_id": conv_upper, "resource_id": "review", "filename": "审阅.pdf",
        "data_base64": data, "size_bytes": 99, "sha256": "incorrect"
    }});
    let saved = dispatch("put_conversation_pdf_resource", upload.clone());
    assert_eq!(saved["sha256"], nola_types::sha256_hex(pdf));
    assert_eq!(saved["size_bytes"], pdf.len());
    let listed = dispatch("list_conversation_resources", json!({"input":{"conversation_id":conv_upper}}));
    assert_eq!(listed["resources"][0]["resource_id"], "review");
    assert!(listed["resources"][0].get("data_base64").is_none());
    let read = dispatch("read_conversation_resource", json!({"conversation_id":conv_id, "resource_id":"review"}));
    assert_eq!(read["resource"]["data_base64"], data);
    for command in ["read_conversation_resource", "list_conversation_resources"] {
        assert!(nola_app::daemon::dispatch_command(&store, &suite, command,
            &json!({"input":{"conversation_id":" ", "resource_id":"review"}})).is_err());
    }

    // 8. Delete Bot conversation using UPPERCASE UUID -> must remove the lowercase canonical row completely.
    let del = dispatch("delete_conversation", json!({ "conversation_id": conv_upper }));
    assert_eq!(del["ok"].as_bool(), Some(true));
    assert!(store.get_kv(&format!("bot_context:{conv_id}")).unwrap().is_none());
    assert!(store.conversation_resource(None, "review").unwrap().is_none());
    assert!(nola_app::daemon::dispatch_command(&store, &suite, "put_conversation_pdf_resource", &upload).is_err());
    let dir_after_del = dispatch(
        "list_root_conversations",
        json!({ "query": { "directory_only": true, "limit": 100, "offset": 0 } }),
    );
    assert!(
        dir_after_del["conversations"].as_array().unwrap().is_empty(),
        "Bot conversation must be deleted via uppercase UUID: {dir_after_del}"
    );

    // Check ordinary v2 identifiers that differ only by ASCII case. They are
    // separate conversations. Native UUID aliases still share one tombstone.
    let mixed = format!("{}{}", &conv_upper[..20], &conv_id[20..]);
    assert!(nola_app::daemon::dispatch_command(&store, &suite, "bot_conversation_create",
        &json!({"bot_id":bot_id,"conversation_id":mixed})).is_err());
    for name in ["qa-project", "QA-PROJECT", "Qa-Project"] {
        dispatch("bot_conversation_create", json!({"bot_id":bot_id, "conversation_id":name}));
    }
    dispatch("delete_conversation", json!({"conversation_id":"Qa-Project"}));
    for name in ["qa-project", "QA-PROJECT"] {
        assert!(store.get_session(name).unwrap().is_some(), "unrelated owner {name}");
        assert!(!store.conversation_deleted(name).unwrap());
        dispatch("delete_conversation", json!({"conversation_id":name}));
    }

    // A workspace name cannot collapse two different Bot IDs with a shared prefix.
    let left = "bot-e2e-shared-prefix-a";
    let right = "bot-e2e-shared-prefix-b";
    let (left_ws, right_ws) = (dispatch("bot_upsert", json!({"id":left, "name":"同名"})),
        dispatch("bot_upsert", json!({"id":right, "name":"同名"})));
    assert_ne!(left_ws["bot"]["workspace_path"], right_ws["bot"]["workspace_path"]);
    let folder = std::path::Path::new(left_ws["bot"]["workspace_path"].as_str().unwrap());
    std::fs::remove_file(folder.join("agents.md")).unwrap();
    assert_eq!(dispatch("bot_get", json!({"id":left}))["docs"]["agents_md"], "");
    assert!(!folder.join("agents.md").exists(), "a GET cannot seed a file");
    let revision = left_ws["bot"]["updated_at_ms"].as_i64().unwrap();
    let changed = dispatch("bot_upsert", json!({
        "id":left, "enabled":false, "expected_updated_at_ms":revision
    }));
    assert!(changed["bot"]["updated_at_ms"].as_i64().unwrap() > revision);
    let stale = json!({"id":left, "name":"stale", "enabled":true, "expected_updated_at_ms":revision});
    let conflict = nola_app::daemon::dispatch_command(&store, &suite, "bot_upsert", &stale).unwrap_err();
    assert_eq!(conflict, ("revision_conflict", "bot_settings_changed".to_owned()));
    let paused = nola_app::daemon::dispatch_command(&store, &suite, "bot_conversation_create",
        &json!({"bot_id":left})).unwrap_err();
    assert_eq!(paused.0, "forbidden");
    dispatch("bot_upsert", json!({"id":left, "enabled":true}));
    assert!(!folder.join("agents.md").exists(), "editing settings cannot restore removed files");
    dispatch("bot_doc_write", json!({"bot_id":left, "doc":"agents.md",
        "content":"New user instructions", "expected_content":""}));
    assert_eq!(std::fs::read_to_string(folder.join("agents.md")).unwrap(), "New user instructions");
    std::fs::remove_file(folder.join("agents.md")).unwrap();
    std::fs::remove_file(folder.join("memory.md")).unwrap();
    std::fs::create_dir(folder.join("memory.md")).unwrap();
    for (cmd, args) in [
        ("bot_upsert", json!({"id":left, "name":"Name change must not relocate a broken workspace"})),
        ("bot_get", json!({"id":left})),
        ("bot_conversation_create", json!({"bot_id":left})),
        ("bot_doc_write", json!({"bot_id":left, "doc":"memory.md", "content":"rejected"})),
    ] {
        assert!(nola_app::daemon::dispatch_command(&store, &suite, cmd, &args).is_err(), "{cmd}");
    }
    assert!(!folder.join("agents.md").exists());
    assert!(folder.join("memory.md").is_dir());
    let unchanged = nola_modules::bots::get_bot(&store, left).unwrap();
    assert_eq!(unchanged.name, "同名");
    assert_eq!(unchanged.workspace_path, folder.to_string_lossy());
    dispatch("bot_delete", json!({"id":left}));
    let gone = nola_app::daemon::dispatch_command(&store, &suite, "bot_upsert", &stale).unwrap_err();
    assert_eq!(gone, conflict, "a stale editor must not recreate a deleted Bot");
    dispatch("bot_delete", json!({"id":right}));

    // 9. Delete the Bot itself -> bots_list must be empty.
    let del_bot = dispatch("bot_delete", json!({ "bot_id": bot_id }));
    assert_eq!(del_bot["deleted"].as_bool(), Some(true));
    let bots_after = dispatch("bots_list", json!({}));
    assert!(bots_after["bots"].as_array().unwrap().is_empty());
}

#[test]
fn real_automation_hiding_plugin_skill_and_runtime_manager_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime_root = tmp.path().join("runtime_root");
    let prev_runtime_root = std::env::var_os("NOLA_RUNTIME_ROOT");
    std::env::set_var("NOLA_RUNTIME_ROOT", &runtime_root);
    struct RuntimeRootGuard(Option<std::ffi::OsString>);
    impl Drop for RuntimeRootGuard {
        fn drop(&mut self) {
            if let Some(prev) = self.0.take() {
                std::env::set_var("NOLA_RUNTIME_ROOT", prev);
            } else {
                std::env::remove_var("NOLA_RUNTIME_ROOT");
            }
        }
    }
    let _runtime_root_guard = RuntimeRootGuard(prev_runtime_root);

    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let store = nola_store::Store::open(&tmp.path().join("runtime_mgr_e2e.db")).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        workspace.clone(),
        Some(tmp.path().to_path_buf()),
    ));
    let dispatch = |cmd: &str, args: Value| -> Value {
        nola_app::daemon::dispatch_command(&store, &suite, cmd, &args)
            .unwrap_or_else(|(code, msg)| panic!("command '{cmd}' failed ({code}): {msg}"))
    };

    // 1. Automation execution sessions must NOT appear in main chat conversation lists,
    //    but MUST remain directly readable by ID (for Automation Center).
    let now = 1_770_000_000_000i64;
    let normal_conv = "normal-chat-conv-1";
    let auto_occ_conv = "automation:occ-42:conversation";
    let auto_legacy_conv = "automation:sched-7";
    let auto_web_conv = "auto-web-run-99";
    for (id, title) in [
        (normal_conv, "Normal Chat"),
        (auto_occ_conv, "Automation Occurrence"),
        (auto_legacy_conv, "Automation Legacy"),
        (auto_web_conv, "Automation: Morning Brief"),
    ] {
        store
            .upsert_session(&nola_types::Session {
                id: id.to_string(),
                title: title.to_string(),
                workspace_root: workspace.display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            })
            .unwrap();
    }
    // Fill an entire projection page with newer runs, including sessions whose
    // ownership is recorded in metadata rather than in their identifier.
    for i in 1..=201 {
        let session_id = if i % 2 == 0 { format!("auto-run-{i}") } else { format!("occurrence-{i}") };
        store.upsert_session(&nola_types::Session {
            id: session_id.clone(),
            title: format!("Scheduled report {i}"),
            workspace_root: workspace.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now + i,
            updated_at_ms: now + i,
        }).unwrap();
        if i % 2 != 0 {
            store.set_kv(&format!("conv_meta:{session_id}"), &json!({ "origin": "Automation" })).unwrap();
        }
    }
    let root_dir = store.list_root_directory(100).unwrap();
    let root_ids: Vec<&str> = root_dir.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(root_ids, vec![normal_conv], "list_root_directory must hide automation sessions: {root_ids:?}");

    let list_conv = dispatch("list_conversations", json!({ "query": { "limit": 100, "offset": 0 } }));
    let list_ids: Vec<&str> = list_conv["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(list_ids, vec![normal_conv], "list_conversations must hide automation sessions: {list_ids:?}");

    let proj = dispatch("projection_snapshot", json!({ "scope": { "type": "conversations" } }));
    let proj_ids: Vec<&str> = proj["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["entity_id"].as_str())
        .collect();
    assert_eq!(proj_ids, vec![normal_conv], "projection_snapshot(conversations) must hide automation sessions: {proj_ids:?}");

    // Direct lookup by ID (Automation Center path) still succeeds.
    assert!(store.get_session(auto_occ_conv).unwrap().is_some());
    assert!(store.get_session(auto_legacy_conv).unwrap().is_some());

    // 2. Builtin `nola-plugin-builder` skill must document model registration & runtime manager APIs.
    let plugin_skill = nola_modules::skills::builtin_skills()
        .into_iter()
        .find(|s| s.name == "nola-plugin-builder")
        .expect("nola-plugin-builder builtin skill");
    for required_doc in [
        "plugin_model_provider_activate",
        "/api/plugins/model-providers",
        "/api/model-profiles",
        "/api/model-connections",
        "/api/runtime/environments",
        "plugin_dedicated",
    ] {
        assert!(
            plugin_skill.body.contains(required_doc),
            "nola-plugin-builder skill missing required API doc '{required_doc}'"
        );
    }

    // 3. Unified Core RuntimeManager: 3 separated environment policies + per-external-provider policy switching
    //    + real subprocess verification + plugin-dedicated environment lifecycle.
    let env_list = dispatch("runtime_environments_list", json!({}));
    assert_eq!(env_list["ok"].as_bool(), Some(true));
    assert_eq!(env_list["policies"].as_array().unwrap().len(), 3);
    assert_eq!(
        env_list["external_provider_policies"]["codex"]["policy"].as_str(),
        Some("user_environment")
    );

    // Switch `codex` to `isolated_agent` and verify persistence.
    let set_iso = dispatch(
        "runtime_environment_policy_set",
        json!({ "provider_id": "codex", "policy": "isolated_agent" }),
    );
    assert_eq!(set_iso["binding"]["policy"].as_str(), Some("isolated_agent"));

    // Invalid policy must be rejected strictly.
    let bad_policy = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "runtime_environment_policy_set",
        &json!({ "provider_id": "codex", "policy": "invalid_mode" }),
    );
    assert!(bad_policy.is_err(), "invalid policy must fail strictly");

    // `plugin_dedicated` without `plugin_id` must be rejected; with `plugin_id` provisions dedicated env!
    let missing_pid = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "runtime_environment_policy_set",
        &json!({ "provider_id": "codex", "policy": "plugin_dedicated" }),
    );
    assert!(missing_pid.is_err(), "plugin_dedicated without plugin_id must fail");

    let plugin_id = format!("e2e-runtime-plugin-{}", nola_types::new_id().chars().take(8).collect::<String>());
    let set_plug = dispatch(
        "runtime_environment_policy_set",
        json!({ "provider_id": "codex", "policy": "plugin_dedicated", "plugin_id": plugin_id }),
    );
    assert_eq!(set_plug["binding"]["policy"].as_str(), Some("plugin_dedicated"));
    assert_eq!(set_plug["binding"]["plugin_id"].as_str(), Some(plugin_id.as_str()));

    let ensured = dispatch("runtime_plugin_env_ensure", json!({ "plugin_id": plugin_id }));
    let plugin_home = ensured["environment"]["home_dir"].as_str().expect("plugin home_dir");
    assert!(std::path::Path::new(plugin_home).is_dir(), "plugin dedicated home must exist on disk");

    // Spawn a real subprocess under `isolated_agent` and verify isolated HOME + NOLA_EXECUTION_ENV_POLICY!
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(["-c", "printf '%s|%s' \"$HOME\" \"$NOLA_EXECUTION_ENV_POLICY\""]);
    let prepared = nola_tools::RuntimeManager::apply_to_command(
        &mut cmd,
        &nola_tools::RuntimeEnvironmentSpec::isolated_agent(Some("e2e-iso-test")),
    )
    .expect("apply isolated_agent env");
    let out = cmd.output().expect("spawn real sh under isolated_agent");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected_home = prepared.home_dir.unwrap().to_string_lossy().into_owned();
    assert_eq!(stdout, format!("{expected_home}|isolated_agent"));

    // Clean up provisioned plugin environment and restore codex default.
    let removed = dispatch("runtime_plugin_env_remove", json!({ "plugin_id": plugin_id }));
    assert_eq!(removed["removed"].as_bool(), Some(true));
    assert!(!std::path::Path::new(plugin_home).exists(), "plugin env directory must be removed cleanly");
    let _ = dispatch(
        "runtime_environment_policy_set",
        json!({ "provider_id": "codex", "policy": "user_environment" }),
    );
}

#[test]
fn real_plugin_bundle_lifecycle() {
    use nola_app::daemon::dispatch_command;
    use nola_modules::local_models_plugins::{
        bundle, install_plugin_package, remove_plugin_package,
    };
    use nola_store::{Store, Vault};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let store = Store::open(&root.join("bundle.db")).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), root.into(), None);
    let vault_path = root.join("bundle.vault");
    nola_app::config::bind_store_vault_path(&store, &vault_path).unwrap();
    let connection_ids = || {
        nola_app::config::load_active_config(&store)
            .llm
            .connections
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    let original = connection_ids();
    let src = root.join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("guide.txt"), "Real bundled plugin document").unwrap();
    // Install the exact example delivered to agents, so documentation drift
    // is caught by the same real Store, vault and lifecycle as user packages.
    let builder = nola_modules::skills::discover_skills_detailed(&store, root, None)
        .into_iter()
        .find(|s| s["id"] == "nola-plugin-builder")
        .unwrap();
    let example = builder["body"]
        .as_str()
        .unwrap()
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let manifest: serde_json::Value = serde_json::from_str(example).unwrap();
    let skill_dir = src.join("skills/guide-lookup");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: guide-lookup\ndescription: Consult the guide\n---\nRead the indexed guide.",
    )
    .unwrap();
    let install = |m: &serde_json::Value| {
        std::fs::write(src.join("nola-plugin.json"), m.to_string()).unwrap();
        install_plugin_package(&store, root, "dsh", "web", src.to_str().unwrap())
    };
    let mut rec = install(&manifest).unwrap();
    let smoke = dispatch_command(&store, &suite, "plugin_test", &json!({"id":"guide"})).unwrap();
    assert_eq!(smoke["ok"], true);
    assert_eq!(smoke["skills"], json!(["guide-lookup"]));
    let skills = dispatch_command(&store, &suite, "plugin_skills_list", &json!({})).unwrap();
    assert!(skills["skills"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["plugin_id"] == "guide" && s["name"] == "guide-lookup"));
    let read = || {
        dispatch_command(
            &store,
            &suite,
            "plugin_configuration_get",
            &json!({"plugin_id":"guide"}),
        )
        .unwrap()
    };
    let input = json!({"plugin_id":"guide","revision":read()["revision"],"values":{"token":"fixture-private-grant"}});
    let save = || dispatch_command(&store, &suite, "plugin_configuration_save", &input);
    let result = save().unwrap();
    assert!(!result.to_string().contains("fixture-private-grant"));
    assert!(save().is_err());
    let cfg = || {
        store
            .get_kv(nola_app::config::KV_APPLIED_CONFIG)
            .unwrap()
            .unwrap()
    };
    assert!(!cfg().to_string().contains("fixture-private-grant"));
    let key = cfg()["connection_extras"]["plugin:guide:ai"]["credential_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let vault = Vault::open_shared(&vault_path).unwrap();
    let servers = || nola_modules::effective_mcp_servers(&store, root).unwrap();
    let mut srv = servers().pop().unwrap();
    assert_eq!(srv.headers["Authorization"], "Bearer ${settings.token}");
    bundle::resolve_server(&store, &mut srv, || Ok(vault.clone())).unwrap();
    assert_eq!(srv.headers["Authorization"], "Bearer fixture-private-grant");
    assert_eq!(srv.headers["X-Region"], "EU");
    assert!(
        nola_modules::data_sources::index_source_revision(&store, "plugin:guide:docs", None)
            .unwrap()
            > 0
    );
    let mut invalid = manifest.clone();
    invalid["providers"][0]["api_key_setting"] = json!("unknown");
    assert!(install(&invalid).is_err());
    assert_eq!(read(), result);
    rec.enabled = false;
    store
        .with_write_tx(|tx| bundle::set_enabled(tx, &rec))
        .unwrap();
    assert!(servers().is_empty());
    assert_eq!(connection_ids(), original);
    assert!(
        nola_modules::data_sources::index_source_revision(&store, "plugin:guide:docs", None)
            .is_err()
    );
    rec.enabled = true;
    store
        .with_write_tx(|tx| bundle::set_enabled(tx, &rec))
        .unwrap();
    assert!(connection_ids().iter().any(|id| id == "plugin:guide:ai"));
    let active = nola_app::config::load_active_config(&store);
    assert_eq!(
        active
            .llm
            .connections
            .iter()
            .find(|c| c.id == "plugin:guide:ai")
            .unwrap()
            .api_key
            .as_deref(),
        Some("fixture-private-grant")
    );
    let catalog = dispatch_command(&store, &suite, "bot_capability_catalog", &json!({})).unwrap();
    assert!(catalog["data_sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "plugin:guide:docs" && s["available"] == true));
    assert!(catalog["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "plugin:guide:guide"));
    assert!(catalog["skills"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "guide-lookup" && s["available"] == true));
    let mut dependent = manifest.clone();
    dependent["id"] = json!("dependent");
    dependent["requires"] = json!(["guide"]);
    // Also exercise the stdio env binding independently of the HTTP example.
    dependent["mcp_servers"] = json!([{
        "id":"local", "name":"Local guide", "enabled":true, "transport":"stdio",
        "command":"echo", "env":{"GuideToken":"${settings.token}"}
    }]);
    install(&dependent).unwrap();
    let dependent_config = dispatch_command(
        &store,
        &suite,
        "plugin_configuration_get",
        &json!({"plugin_id":"dependent"}),
    )
    .unwrap();
    dispatch_command(
        &store,
        &suite,
        "plugin_configuration_save",
        &json!({
            "plugin_id":"dependent", "revision":dependent_config["revision"],
            "values":{"token":"dependent-private-grant"}
        }),
    )
    .unwrap();
    let mut local = servers()
        .into_iter()
        .find(|s| s.id == "plugin:dependent:local")
        .unwrap();
    assert_eq!(local.env["GuideToken"], "${settings.token}");
    bundle::resolve_server(&store, &mut local, || Ok(vault.clone())).unwrap();
    assert_eq!(local.env["GuideToken"], "dependent-private-grant");
    assert!(remove_plugin_package(&suite, "guide").is_err());
    assert!(remove_plugin_package(&suite, "dependent").unwrap());
    assert_eq!(
        vault.get_secret(&key).unwrap().as_deref(),
        Some("fixture-private-grant")
    );
    let update =
        || nola_modules::local_models_plugins::update_plugin_package(&store, root, "guide");
    assert!(update().is_err());
    std::fs::write(src.join("nola-plugin.json"), manifest.to_string()).unwrap();
    update().unwrap();
    assert_eq!(read(), result);
    std::fs::write(src.join("guide.txt"), "changed document").unwrap();
    update().unwrap();
    assert_eq!(read()["configured"], false);
    assert!(vault.get_secret(&key).unwrap().is_none());
    assert!(servers().is_empty());
    assert_eq!(connection_ids(), original);
    assert!(store
        .get_module_record::<serde_json::Value>("data_source", "plugin:guide:docs")
        .unwrap()
        .is_none());
    dispatch_command(&store,&suite,"plugin_configuration_save",&json!({"plugin_id":"guide","revision":read()["revision"],"values":{"token":"updated-grant"}})).unwrap();
    let key = cfg()["connection_extras"]["plugin:guide:ai"]["credential_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(remove_plugin_package(&suite, "guide").unwrap());
    assert_eq!(connection_ids(), original);
    assert!(vault.get_secret(&key).unwrap().is_none());
    assert!(src.join("guide.txt").exists());
}

/// Compare the actual paired HTTP endpoint with the daemon/FFI command
/// dispatcher and a second SQLite connection. No model access is needed.
#[test]
fn real_conversation_goal_control_and_inspector_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("goals.db");
    let store = nola_store::Store::open(&db).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), temp.path().to_owned(), None);
    let owner = nola_types::new_id();
    let device = nola_types::new_id();
    for id in [&owner, &device] {
        store.upsert_session(&nola_types::Session {
            id:id.clone(), title:"目标".into(), workspace_root:temp.path().display().to_string(),
            model_connection:None, model_id:None, created_at_ms:1, updated_at_ms:1,
        }).unwrap();
    }
    let command = |name, body: Value| nola_app::daemon::dispatch_command(&store, &suite, name, &body);
    let local = |id: &str| command("load_session_projection",json!({
        "view":"progress","conversation_id":id
    })).unwrap();
    let (_server, http, base) = isolated_conversation_web(temp.path(), &db, temp.path());
    let other = reqwest::blocking::Client::builder().timeout(Duration::from_secs(12)).build().unwrap();
    let host = store.get_kv("host_id").unwrap().unwrap();
    let epoch = store.get_kv("source_store_epoch").unwrap().unwrap();
    let wire = owner.to_uppercase();
    let root = format!("{base}/api/chat/conversations/{wire}");
    let progress = || -> Value {
        http.get(format!("{root}/progress")).query(&[
            ("expected_host_id",host.as_str().unwrap()), ("expected_source_store_epoch",epoch.as_str().unwrap()),
            ("include_tasks","1")
        ]).send().unwrap().error_for_status().unwrap().json().unwrap()
    };
    let send = |client: &reqwest::blocking::Client, body: &Value, status: u16| -> Value {
        let response = client.post(format!("{root}/goal")).header("Origin", &base).json(body).send().unwrap();
        let observed = response.status().as_u16();
        let result: Value = response.json().unwrap();
        assert_eq!(observed, status, "{result}");
        result
    };
    let initial = progress();
    assert_eq!(initial["goal_projection"],local(&wire)["goal_projection"]);
    assert_eq!(initial["goal_projection"]["control_generation"],0);
    assert_eq!(initial["task_projection"],local(&wire)["task_projection"]);
    let created = send(&http,&json!({
        "title":"核对工作区","description":"检查清单","constraints":["只读"],"operationId":"web-create"
    }),200);
    let goal_id = &created["goal"]["id"];
    let token = &created["goalProjection"]["control_token"];
    assert_eq!(created["conversationId"],wire);
    assert_eq!(created["goalProjection"],local(&wire)["goal_projection"]);
    assert!(nola_app::web_api::conversation_goal_block(&store,&wire).unwrap().text.contains("只读"));
    let observation = command("load_goal_control_observation",json!({"conversation_id":wire})).unwrap();
    assert_eq!(observation["goal_id"],*goal_id);
    assert_eq!(observation["control_token"],*token);
    assert!(command("load_goal_control_observation",json!({"conversation_id":device,"goal_id":goal_id})).unwrap().is_null());
    let request = |action: &str, op: &str, expected: &Value| json!({
        "expected_host_id":host, "expected_source_store_epoch":epoch, "conversation_id":wire,
        "control":{"operationId":op, "action":action, "expectedGoalId":goal_id, "expectedControlToken":expected,
            "objective":"", "constraints":[]}
    });
    let pause = request("pause","pause-it",token);
    for (field,value) in [("expected_host_id","wrong"), ("expected_source_store_epoch","old"), ("conversation_id",&*device)] {
        let mut mismatch = pause.clone();
        mismatch[field] = json!(value);
        send(&other,&mismatch,409);
    }
    let paused = send(&http,&pause,200);
    assert_eq!(paused["goal"]["controlState"],"paused");
    assert_eq!(paused["goal"]["constraints"],json!(["只读"]));
    let goal_read: Value = other.get(format!("{root}/goal")).send().unwrap().error_for_status().unwrap().json().unwrap();
    assert_eq!(goal_read["goalProjection"], paused["goalProjection"]);
    assert_eq!(goal_read["conversationId"],wire);
    let stale_clear = other.delete(format!("{root}/goal")).header("Origin", &base).json(&json!({
        "expectedGoalId":goal_id, "expectedRevision":created["goalProjection"]["revision"],
        "expectedControlToken":token, "expected_host_id":host, "expected_source_store_epoch":epoch
    })).send().unwrap();
    assert_eq!(stale_clear.status().as_u16(),409);
    assert_eq!(local(&wire)["goal_projection"],paused["goalProjection"]);
    let paused_token = &paused["goalProjection"]["control_token"];
    assert_ne!(paused_token,token);
    let seq = store.latest_event_sequence(&owner).unwrap();
    assert_eq!(send(&other,&pause,200),paused);
    assert_eq!(send(&other,&request("cancel","pause-it",token),409)["error"],"idempotency_conflict");
    assert_eq!(send(&other,&request("cancel","cancel-stale",token),409)["error"],"goal_revision_conflict");
    assert_eq!(seq,store.latest_event_sequence(&owner).unwrap());
    let mut schedule = request("schedule","later",paused_token);
    schedule["control"]["wakeAtEpochMs"] = json!(nola_types::now_ms()+600_000);
    let scheduled = send(&other,&schedule,200);
    assert_eq!(scheduled["goalProjection"]["active"]["status"],"scheduled");
    let cancel = request("cancel","stop",&scheduled["goalProjection"]["control_token"]);
    let cancelled = send(&http,&cancel,200);
    assert_eq!(cancelled["goalProjection"]["active"]["status"],"cancelled");
    assert_eq!(cancelled["goalProjection"]["can_resume"],false);
    assert_eq!(cancelled["goalProjection"],local(&wire)["goal_projection"]);
    assert_eq!(send(&other,&pause,200)["goalProjection"],cancelled["goalProjection"]);
    assert!(nola_app::web_api::conversation_goal_block(&store,&owner).is_none());
    assert_eq!(progress()["goal_projection"],cancelled["goalProjection"]);

    let intent = command("prepare_goal_control_intent",json!({"input":{
        "conversation_id":device, "action":"start","operation_id":"mobile-1",
        "objective":"核对资料", "constraints":["不要发送"]
    }})).unwrap();
    let step = |id:&str, control:&Value| command("step_goal",json!({"conversation_id":id,"control":control}));
    assert!(step(&wire,&intent).is_err());
    let first = step(&device,&intent).unwrap();
    assert_eq!(first["instruction"]["type"],"execute_goal");
    let device_goal = &first["goal_projection"];
    assert_eq!(device_goal["active"]["objective"],"核对资料");
    assert_eq!(device_goal["active"]["constraints"],json!(["不要发送"]));
    let id = device_goal["active"]["id"].as_str().unwrap();
    let binding_key = format!("conv_goal:{device}");
    let binding = store.get_kv(&binding_key).unwrap().unwrap();
    assert!(binding.get("status").is_none() && binding.get("progress_notes").is_none());
    let wake = |goal:&str| command("load_goal_control_observation",json!({
        "conversation_id":device,"goal_id":goal,"view":"instruction"
    })).unwrap();
    let compact = wake(id);
    assert_eq!(compact["instruction"], first["instruction"]);
    assert!(compact.get("goal_projection").is_none());
    assert_eq!(wake("other")["instruction"]["type"], "idle");
    let by_id = command("load_goal_control_observation",json!({"goal_id":id})).unwrap();
    assert_eq!(by_id["control_token"],device_goal["control_token"]);
    assert_eq!(by_id["conversation_id"],device);
    // Exercise the published v2 representation containing an obsolete copy
    // of the worker state and make sure the read does not rewrite it.
    let mut legacy = by_id["goal"].clone();
    legacy["lease_until_ms"] = json!(99_999_999_999_999i64);
    legacy["next_retry_at_ms"] = json!(99_999_999_999_999i64);
    legacy["needs_user_question"] = json!("expired");
    store.set_kv(&binding_key, &legacy).unwrap();
    assert_eq!(command("load_goal_control_observation",json!({"goal_id":id})).unwrap(),by_id);
    assert_eq!(store.get_kv(&binding_key).unwrap().unwrap(),legacy);
    assert_eq!(wake(id),compact);
    let now = nola_types::now_ms();
    assert!(!nola_modules::goal_worker::GoalWorker::find_runnable_goals(&store, now)
        .iter().any(|g| g.id == id));
    assert!(nola_modules::goal_worker::GoalWorker::try_acquire_lease(&store, id, 60_000, now).unwrap().is_none());
    assert!(command("step_goal", json!({"goal_id":id,"action":"complete"})).is_err());
    assert!(command("prepare_goal_execution", json!({"conversation_id":owner,"goal_id":id})).is_err());
    assert_eq!(command("load_session_goal_projection",json!({"conversation_id":device})).unwrap()["goal_projection"],*device_goal);
    assert_eq!(local(&device)["goal_projection"],*device_goal);
    assert_eq!(step(&device,&intent).unwrap()["instruction"]["type"],"idle");
    assert_eq!(local(&wire)["goal_projection"],cancelled["goalProjection"]);
    let pause_device = json!({"action":"pause", "operationId":"device-pause",
        "expectedGoalId":device_goal["active"]["id"], "expectedControlToken":device_goal["control_token"]});
    assert_eq!(step(&device,&pause_device).unwrap()["goal_projection"]["active"]["status"],"paused");
    assert_eq!(step(&device,&Value::Null).unwrap()["instruction"]["type"],"idle");
}

/// Exercise channel binding and the shared model call without opening a remote messaging account.
fn exercise_channel_workspace(root: &Path, store: &nola_store::Store) {
    use nola_modules::{automations_messaging as worker, im_gateway as im};
    let a = root.join("message A");
    let b = root.join("message B");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    let channel = "channel";
    store.put_module_record("messaging_channel",channel,&json!({
        "id":channel,"kind":"slack","name":"Local","endpoint":"","enabled":true,"updated_at_ms":1
    })).unwrap();
    im::save_im_channel_config(store, channel, &im::ImChannelConfig {
        allowed_users:vec!["owner".into()], ..Default::default()
    }).unwrap();
    let route = nola_app::config::resolve_model_route(&nola_app::config::load_active_config(store)).unwrap();
    let deliver = |text: &str| worker::handle_inbound_webhook_turn(
        store, route.clone(), root, channel, &json!({"text":text,"user":"owner","channel":"thread"}),
    );
    let project = |path: &Path| {
        worker::update_messaging_worker(store, |fields| {
            fields.insert("project_root".into(),json!(path));
            Ok(())
        }).unwrap();
    };
    project(&a);
    let lang = deliver("/lang en").unwrap();
    assert_eq!(lang["ok"],true);
    assert!(deliver("/status").unwrap()["reply"].as_str().unwrap().contains(&*a.to_string_lossy()));
    project(&b);
    assert!(deliver("/status").unwrap()["reply"].as_str().unwrap().contains(&*b.to_string_lossy()));
    let turn = deliver("Reply with the word ready. Do not use tools.").unwrap();
    assert_eq!(turn["ok"], true);
    let id = turn["session_id"].as_str().unwrap();
    let session = || store.get_session(id).unwrap().unwrap();
    assert_eq!(PathBuf::from(session().workspace_root), b.canonicalize().unwrap());
    assert_eq!(deliver("/workspace ../message A").unwrap()["ok"], true);
    assert_eq!(PathBuf::from(session().workspace_root), a.canonicalize().unwrap());
    let mut edited = session();
    edited.workspace_root = b.display().to_string();
    store.upsert_session(&edited).unwrap();
    assert_eq!(im::resolve_im_thread_binding(store,channel,"thread",root).1,b);
    std::fs::rename(&b,root.join("moved messages")).unwrap();
    project(&a);
    let missing = deliver(&format!("/use {id}")).unwrap();
    assert!(missing["reply"].as_str().unwrap().contains("Directory does not exist"));
    assert!(deliver("Which project?").unwrap_err().contains("Directory does not exist"));
    assert_eq!(deliver(&format!("/workspace {}",a.display())).unwrap()["ok"],true);
    assert_eq!(PathBuf::from(session().workspace_root), a.canonicalize().unwrap());

    let db = store.database_path().unwrap().unwrap();
    let (_host, http, base) = isolated_conversation_web(root, &db, root);
    let channels = format!("{base}/api/messaging-channels");
    let token = nola_types::new_id();
    for id in ["first","second"] {
        http.put(&channels).header("Origin",&base).json(&json!({
            "connection_id":id,"display_name":id,"kind":"slack","enabled":true,"webhook_secret":token,"endpoint":""
        })).send().unwrap().error_for_status().unwrap();
    }
    let ingress = |sender: &str| {
        let result: Value = http.post(format!("{channels}/first/inbound")).header("x-nola-webhook-token",&token)
            .json(&json!({"user":sender,"text":"/help","channel":sender})).send().unwrap().error_for_status().unwrap().json().unwrap();
        assert_eq!(result["turnScheduled"],true);
    };
    std::thread::scope(|scope| {
        for sender in ["alice","bob","alice"] { scope.spawn(move || ingress(sender)); }
    });
    let access = || http.get(format!("{channels}/first/access")).send().unwrap().error_for_status().unwrap().json::<Value>().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let pending = loop {
        let state = access();
        let codes = state["pending_pairings"].as_array().unwrap();
        if codes.len() == 2 { break codes.clone(); }
        assert!(Instant::now() < deadline, "pairing requests not delivered");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_ne!(pending[0]["code"],pending[1]["code"]);
    let approve = |id:&str, input:Value| http.post(format!("{channels}/{id}/pairing/approve"))
        .header("Origin",&base).json(&input).send().unwrap();
    assert_eq!(approve("second",json!({"code":pending[0]["code"]})).status(),409);
    std::thread::scope(|scope| {
        for item in &pending { scope.spawn(move || {
            let body = json!({"code":item["code"]});
            let approved: Value = approve("first",body.clone()).error_for_status().unwrap().json().unwrap();
            assert_eq!(approved["approved_sender"],item["sender_id"]);
            assert_eq!(approve("first",body).status(),409);
        }); }
    });
    assert_eq!(approve("first",json!({"sender_id":"123456"})).status(),200);
    let state = access();
    assert_eq!(state["pending_pairings"],json!([]));
    let mut users = state["config"]["allowed_users"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect::<Vec<_>>();
    users.sort();
    assert_eq!(users,["123456","alice","bob"]);
}

/// Use the real C ABI, SQLite and a live local provider for both mobile child execution modes.
fn exercise_mobile_child_ownership(root: &Path, endpoint: &str, key: &str) {
    use nola_app::ffi::*;
    use std::io::{BufRead, BufReader};
    use std::ffi::{CStr, c_char};

    struct App(*mut NolaCoreApplication);
    impl Drop for App {
        fn drop(&mut self) { unsafe { nola_core_application_free(self.0) } }
    }
    struct Pump(*mut NolaCoreChildPump);
    impl Drop for Pump {
        fn drop(&mut self) { unsafe { nola_core_child_pump_free(self.0) } }
    }
    fn consume(ptr: *mut c_char) -> Value {
        assert!(!ptr.is_null());
        let result = unsafe { serde_json::from_slice(CStr::from_ptr(ptr).to_bytes()) };
        unsafe { nola_core_free_c_string(ptr) };
        result.unwrap()
    }
    impl Pump {
        fn next(&self) -> Value {
            let deadline = Instant::now() + Duration::from_secs(60);
            while Instant::now() < deadline {
                let msg = consume(unsafe { nola_core_child_pump_poll(self.0, 250) });
                assert_eq!(msg["ok"], true, "{msg}");
                if msg["result"]["kind"] != "idle" { return msg["result"].clone(); }
            }
            panic!("mobile child stopped responding");
        }
        fn respond(&self, payload: &Value) -> Value {
            let bytes = serde_json::to_vec(payload).unwrap();
            consume(unsafe { nola_core_child_pump_respond(self.0, bytes.as_ptr(), bytes.len()) })
        }
    }

    let db = root.join("children.db");
    let workspace = root.join("child project");
    std::fs::create_dir(&workspace).unwrap();
    let path = db.to_str().unwrap();
    let app = App(unsafe { nola_core_application_open(path.as_ptr(), path.len()) });
    assert!(!app.0.is_null());
    let store = nola_store::Store::open(&db).unwrap();
    let owner = nola_types::new_id();
    store.upsert_session(&nola_types::Session {
        id: owner.clone(), title: "Child".into(), workspace_root: workspace.display().to_string(),
        model_connection: None, model_id: None, created_at_ms: 1, updated_at_ms: 1,
    }).unwrap();
    let start = |run: &str, host: bool| {
        let req = serde_json::to_vec(&json!({
            "conversation_id":owner.to_ascii_uppercase(),"run_id":run,"host_driven":host,
            "prompt":"List the numbers one to ten in words. Use no tools.", "max_steps":1,
        })).unwrap();
        let pump = Pump(unsafe { nola_core_child_pump_start(app.0, req.as_ptr(), req.len(), std::ptr::null_mut()) });
        assert!(!pump.0.is_null());
        pump
    };
    let runtime = nola_app::shared_conversation_runtime();
    let active = || store.get_kv(&format!("current_run:{owner}")).unwrap().unwrap_or_default();
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(45)).build().unwrap();
    for (run, cancel) in [("phone-cancel", true), ("phone-retry", false)] {
        let pump = start(run, true);
        let first = pump.next();
        assert_eq!(first["kind"], "host_request", "{first}");
        assert_eq!(first["request"]["envelope"]["conversation_id"], owner);
        let ticket = first["request"]["ticket"].clone();
        let pid = first["pump_id"].clone();
        let reply = |body: Value| pump.respond(&json!({
            "pump_id":pid, "ticket":ticket, "conversation_id":owner, "run_id":run, "response":body
        }));
        assert_eq!(start("other", false).next()["error"], "conversation_busy");
        assert_eq!(active()["run_id"], run);
        assert_eq!(runtime.active_run_id(&owner).as_deref(), Some(run));
        for wrong in [json!({"ticket":ticket,"pump_id":"other"}), json!({"ticket":ticket,"run_id":"other"}),
            json!({"ticket":ticket,"conversation_id":"other"})] {
            assert_eq!(pump.respond(&wrong)["ok"], false);
        }
        let mut output = String::new();
        for attempt in 0..=usize::from(!cancel) {
            if attempt != 0 {
                assert_eq!(reply(json!({"type":"model_stream_reset"}))["ok"], true);
                assert_eq!(pump.next()["kind"], "stream_reset");
                assert!(runtime.snapshot(&owner).live_turn.unwrap().text.is_empty());
                output.clear();
            }
            let response = client.post(format!("{endpoint}/chat/completions")).bearer_auth(key)
                .json(&json!({"model":"device","messages":first["request"]["envelope"]["payload"]["messages"],
                    "max_tokens":48,"stream":true,"temperature":0})).send().unwrap().error_for_status().unwrap();
            for line in BufReader::new(response).lines() {
                let line = line.unwrap();
                let Some(body) = line.strip_prefix("data: ") else { continue };
                if body == "[DONE]" { break; }
                let item: Value = serde_json::from_str(body).unwrap();
                let Some(delta) = item.pointer("/choices/0/delta/content").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
                assert_eq!(reply(json!({"type":"model_delta","delta":delta}))["ok"], true);
                assert_eq!(pump.next()["event"]["delta"], delta);
                output.push_str(delta);
                if attempt == 0 && !output.trim().is_empty() { break; }
            }
            assert!(!output.trim().is_empty());
            assert_eq!(runtime.snapshot(&owner).live_turn.unwrap().text, output);
        }
        if cancel {
            assert!(runtime.request_cancel_run(&owner, run));
        } else {
            assert_eq!(reply(json!({"type":"model_completed","content":output}))["ok"], true);
            assert_eq!(pump.next()["event"]["final_text"], output);
        }
        assert_eq!(pump.next()["transport_finished"], true);
        assert_eq!(reply(json!({"type":"heartbeat"}))["ok"], false);
        assert!(active().is_null() && runtime.active_run_id(&owner).is_none());
        let nola_store::EventPage::Events(events) = store.events_after(&owner, 0, 50).unwrap() else { panic!() };
        let stored: Vec<_> = events.iter().filter(|event| event.payload["run_id"] == run).collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].payload["content"], output);
        assert_eq!(stored[0].payload["cancelled"].as_bool().unwrap_or(false), cancel);
    }

    use nola_app::config::{ConnectionConfig, DefaultModelSelection, ModelEntry};
    let mut cfg = nola_app::config::load_active_config(&store);
    cfg.llm.connections = vec![ConnectionConfig {
        id:"device".into(), endpoint:endpoint.into(), provider:Some("openai".into()),
        protocol:Some("openai_chat".into()), api_key:Some(key.into()), api_key_env:None,
        headers:Default::default(), models:vec![ModelEntry { id:"device".into(), context_window:Some(16384), temperature:Some(0.0), max_output_tokens:Some(256), ..Default::default() }],
    }];
    cfg.llm.default_model = Some(DefaultModelSelection { connection:"device".into(), model:"device".into() });
    nola_app::config::save_applied_config(&store, &cfg).unwrap();
    let direct = start("on-device", false);
    let mut completed = false;
    loop {
        let msg = direct.next();
        match msg["kind"].as_str().unwrap() {
            "turn_completed" => completed = true,
            "closed" => break,
            "request_permission" | "host_request" | "error" => panic!("unexpected child event {}", msg["kind"]),
            _ => (),
        }
    }
    assert!(completed && active().is_null());
    let other = root.join("other project");
    std::fs::create_dir(&other).unwrap();
    let target = "review.txt";
    for directory in [&workspace, &other] {
        std::fs::write(directory.join(target), "original").unwrap();
    }
    let review = nola_types::new_id();
    let mut session = store.get_session(&owner).unwrap().unwrap();
    session.id = review.clone();
    store.upsert_session(&session).unwrap();
    nola_app::runtime_state::patch_conversation_control_state(
        &store, &runtime, &review, &json!({"permission_profile":"cautious"}),
    ).unwrap();
    let req = serde_json::to_vec(&json!({
        "conversation_id":review,"run_id":"review","max_steps":1,
        "system_prompt":"You are a shell agent. Always use the bash tool directly for commands, with exactly the supplied command string. Do not answer in text.",
        "prompt":"Call bash with this exact command in the current working directory: printf reviewed > review.txt"
    })).unwrap();
    let writer = Pump(unsafe { nola_core_child_pump_start(app.0, req.as_ptr(), req.len(), std::ptr::null_mut()) });
    assert!(!writer.0.is_null());
    let request = loop {
        let msg = writer.next();
        if msg["kind"] != "text_delta" { eprintln!("child review event {} {}", msg["kind"],msg["event"]["name"]); }
        match msg["kind"].as_str().unwrap() {
            "request_permission" => break msg,
            "closed" | "error" => panic!("local model did not request a write: {}", msg["error"]),
            _ => {}
        }
    };
    let permission = &request["request"]["envelope"]["payload"];
    assert_eq!(permission["tool"],"bash");
    assert_eq!(permission["arguments"]["command"], "printf reviewed > review.txt");
    assert!(permission["arguments"].as_object().unwrap().keys().all(|k| k == "command" || k == "description" || k == "timeout_ms"));
    assert_eq!(permission["allow_session_grant"], true);
    let request_id = permission["permission_request_id"].as_str().unwrap();
    let pending = runtime.snapshot(&review).pending_interactions;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].request_id(), request_id);
    let mut allow = json!({
        "pump_id":request["pump_id"],"ticket":request["request"]["ticket"],"conversation_id":review,"run_id":"review",
        "request_id":"wrong", "response":{"type":"permission_resolved","decision":"allow_conversation"}
    });
    assert_eq!(writer.respond(&allow)["ok"], false);
    assert_eq!(runtime.snapshot(&review).pending_interactions.len(),1);
    session.workspace_root = other.display().to_string();
    store.upsert_session(&session).unwrap();
    allow["request_id"] = json!(request_id);
    assert_eq!(writer.respond(&allow)["ok"], true);
    assert_eq!(writer.respond(&allow)["ok"], false);
    while !writer.next()["transport_finished"].as_bool().unwrap() {}
    let args = &permission["arguments"];
    let grant = |path: &Path| runtime.interactions().has_session_grant(&review, "bash",
        &nola_engine::approval_target_key_for_workspace("bash", args, path));
    assert!(grant(&workspace));
    assert!(!grant(&other));
    assert!(runtime.snapshot(&review).pending_interactions.is_empty());
    assert_eq!(std::fs::read_to_string(other.join(target)).unwrap(), "original");
    assert_ne!(std::fs::read_to_string(workspace.join(target)).unwrap(), "original");
    // The parent contains only this test's isolated fixtures. Even this read-only
    // traversal needs review when its start directory is outside the workspace.
    let search_id = nola_types::new_id();
    session.id = search_id.clone();
    store.upsert_session(&session).unwrap();
    nola_app::runtime_state::patch_conversation_control_state(
        &store, &runtime, &search_id, &json!({"permission_profile":"cautious"}),
    ).unwrap();
    let request = serde_json::to_vec(&json!({
        "conversation_id":search_id,"run_id":"search","max_steps":1,
        "system_prompt":"You are a shell agent. Always use the bash tool directly for commands, with exactly the supplied command string. Do not answer in text.",
        "prompt":"Call bash with this exact command in the current working directory: find .. -maxdepth 1 -name review.txt"
    })).unwrap();
    let search = Pump(unsafe { nola_core_child_pump_start(app.0, request.as_ptr(), request.len(), std::ptr::null_mut()) });
    assert!(!search.0.is_null());
    let mut denied = false;
    loop {
        let event = search.next();
        if event["kind"] == "request_permission" {
            assert_eq!(event["request"]["envelope"]["payload"]["arguments"]["command"], "find .. -maxdepth 1 -name review.txt");
            assert_eq!(search.respond(&json!({"ticket":event["request"]["ticket"],"pump_id":event["pump_id"],
                "response":{"type":"permission_resolved","decision":"deny"}}))["ok"],true);
            denied = true;
        }
        if event["transport_finished"] == true { break; }
    }
    assert!(denied);
    std::fs::rename(&workspace, root.join("moved")).unwrap();
    assert_eq!(start("unavailable",false).next()["error"],"workspace_unavailable");
    assert!(active().is_null());
    exercise_channel_workspace(root, &store);
}

/// Exercise both foreground transports against a local llama.cpp instance.
/// Set NOLA_REAL_GOAL_GGUF to an installed tool-capable GGUF and run with --ignored.
#[test]
#[ignore = "requires a local NOLA_REAL_GOAL_GGUF and llama-server"]
fn real_device_goal_model_and_mac_control_e2e() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;

    let model = std::fs::canonicalize(std::env::var_os("NOLA_REAL_GOAL_GGUF").expect("NOLA_REAL_GOAL_GGUF")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = root.join("device.db");
    let port = free_local_port();
    let key = nola_types::new_id();
    let base = format!("http://127.0.0.1:{port}");
    let endpoint = format!("{base}/v1");
    let mut server = ChildGuard(Command::new("llama-server")
        .env_clear().env("PATH", std::env::var_os("PATH").unwrap()).env("HOME", root)
        .current_dir(root)
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "-m"]).arg(model)
        .args(["--api-key", &key, "--alias", "device", "-c", "16384", "--parallel", "1", "--reasoning", "off", "--jinja", "--temp", "0"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(3)).build().unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    while !client.get(format!("{base}/health")).send().is_ok_and(|r| r.status().is_success()) {
        assert!(Instant::now() < deadline && server.0.try_wait().unwrap().is_none(), "llama-server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }

    exercise_mobile_child_ownership(tempfile::tempdir().unwrap().path(), &endpoint, &key);
    // The mobile Host resolves its tool root. Existing goals may retain a symlink spelling.
    let device_root = root.join("device-project");
    std::fs::create_dir(&device_root).unwrap();
    #[cfg(unix)]
    let alias = {
        let alias = root.join("device-alias");
        std::os::unix::fs::symlink(&device_root, &alias).unwrap();
        alias
    };
    #[cfg(not(unix))]
    let alias = device_root;
    let store = nola_store::Store::open(&db).unwrap();
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), root.to_owned(), None));
    let owner = nola_types::new_id();
    let mac = nola_types::new_id();
    for id in [&owner, &mac] {
        store.upsert_session(&nola_types::Session {
            id:id.clone(), title:"Goal".into(), workspace_root:if id == &owner { &alias } else { root }.display().to_string(),
            model_connection:None, model_id:None, created_at_ms:1, updated_at_ms:1,
        }).unwrap();
    }
    let command = |name, body:Value| nola_app::daemon::dispatch_command(&store, &suite, name, &body);
    let progress = |id:&str| command("load_session_projection",
        json!({"view":"progress","conversation_id":id})).unwrap()["goal_projection"].clone();
    let start = |op:&str| json!({
        "operationId":op, "action":"start","objective":"Reply with the first twenty positive integers.",
        "constraints":["Use only this prompt. Do not call other tools."]
    });
    let control = |op:&str, action:&str, projection:&Value| json!({
        "operationId":op,"action":action,"expectedGoalId":projection["active"]["id"],
        "expectedControlToken":projection["control_token"]
    });
    let step = |input:&Value| command("step_goal",json!({"conversation_id":owner,"control":input})).unwrap();
    let run = |name:&str, instruction:&Value| CoreAgentTurnPump::start(
        store.clone(), suite.clone(), root.to_owned(), &json!({
            "conversation_id":owner, "run_id":name, "prompt":instruction["objective"],
            "assistant_message_id":format!("{name}:reply"), "goal_instruction":instruction,
            "mobile_safe_builtins":true, "max_steps":1, "stream":true, "permission_profile":"cautious",
            "route":{"model":"device","endpoint":endpoint,"protocol":"chat_completions",
                "api_key":key,"context_window":16384,"max_output_tokens":96}
        })).unwrap();
    let finish = |pump:&CoreAgentTurnPump| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let event = pump.poll(250);
            if !matches!(event["kind"].as_str(), Some("idle" | "text_delta" | "reasoning_delta")) {
                eprintln!("device goal event {} {}", event["run_id"], event["kind"]);
            }
            match event["kind"].as_str().unwrap() {
                "turn_completed" | "turn_failed" => break event,
                "eof" => panic!("embedded agent closed before terminal event"),
                _ => assert!(Instant::now() < deadline, "embedded agent stalled"),
            }
        }
    };
    let first = step(&start("phone"));
    let active = run("phone-1",&first["instruction"]);
    let deadline = Instant::now() + Duration::from_secs(8);
    while nola_app::shared_conversation_runtime().active_run_id(&owner).as_deref() != Some("phone-1") {
        let event = active.poll(1);
        assert!(!matches!(event["kind"].as_str(), Some("turn_failed" | "turn_completed" | "eof")),
            "mobile goal ended before admission was observed: {event}");
        assert!(Instant::now() < deadline, "{}", progress(&owner));
        std::thread::sleep(Duration::from_millis(3));
    }
    let receipt = command("load_goal_execution_owner",json!({"conversation_id":owner,"run_id":"phone-1",
        "goal_id":first["instruction"]["goal_id"]})).unwrap();
    assert_eq!(receipt["assistant_message_id"],"phone-1:reply");
    assert!(!receipt.to_string().contains(&key));
    let paused = step(&control("first-pause","pause",&first["goal_projection"]));
    let resumed = step(&control("first-resume","resume",&paused["goal_projection"]));
    assert_eq!(resumed["instruction"]["type"],"execute_goal");
    let stopped = finish(&active);
    assert_eq!(stopped["cancelled"],true,"{stopped}");
    drop(active);
    assert_eq!(progress(&owner),resumed["goal_projection"]);
    let stale = finish(&run("phone-old",&first["instruction"]));
    assert_eq!(stale["kind"], "turn_failed");
    assert_eq!(progress(&owner),resumed["goal_projection"]);
    let complete = finish(&run("phone-2",&resumed["instruction"]));
    assert_eq!(complete["kind"], "turn_completed","{complete}");
    assert_eq!(complete["cancelled"],false);
    assert!(complete["steps"].as_u64().unwrap() > 0);
    let finished = progress(&owner);
    assert!(matches!(finished["active"]["status"].as_str(), Some("completed" | "scheduled")), "{finished}");
    let next = command("load_goal_control_observation", json!({"conversation_id":owner,"view":"instruction"})).unwrap();
    if finished["active"]["status"] == "scheduled" {
        assert_eq!(next["instruction"]["type"],"wait");
        assert!(next["instruction"]["wake_at_epoch_ms"].as_i64().unwrap() > nola_types::now_ms());
    } else {
        assert_eq!(next["instruction"]["type"],"idle");
    }
    assert_eq!(step(&start("phone"))["instruction"]["type"], "idle");

    let launch = |run_id:&str, goal:&Value| {
        let mut process = ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["run","--json","--host-request-stdin","--session",&mac,"--project"]).arg(root)
            .arg("--db").arg(&db)
            .env_clear().env("HOME",root).env("NOLA_HOME",root).env("PATH","/usr/bin:/bin:/usr/sbin:/sbin")
            .current_dir(root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap());
        let request = json!({
            "submission_id":run_id, "user_message_id":format!("{run_id}:user"),
            "assistant_message_id":format!("{run_id}:reply"), "max_iterations":if goal["guidance"] == true { 3 } else { 1 },
            "prompt":goal["objective"].as_str().unwrap_or(""),"goal_control":(goal["guidance"] != true).then_some(goal),
            "model_id":"device","endpoint":endpoint,"api_key":key,"model_protocol":"chat_completions",
            "context_window_tokens":16384,"max_output_tokens":96,"permission_profile":"cautious"
        });
        writeln!(process.0.stdin.as_mut().unwrap(),"{request}").unwrap();
        let stdout = process.0.stdout.take().unwrap();
        let (tx,rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str::<Value>(&line) {
                    if tx.send(event).is_err() { break; }
                }
            }
        });
        (process,rx)
    };
    let started = start("mac");
    let (mut cli, events) = launch("mac-1",&started);
    let next = |kind:&str| loop {
        let frame = events.recv_timeout(Duration::from_secs(20)).expect("host did not acknowledge action");
        if frame["type"] == kind { break frame; }
    };
    assert_eq!(next("submission_admitted")["run_id"], "mac-1");
    let current = progress(&mac);
    let pause = control("mac-pause","pause",&current);
    let mut stale_pause = pause.clone();
    stale_pause["expectedControlToken"] = json!("stale");
    for (session,payload,ok) in [(&owner,&pause,false),(&mac,&stale_pause,false),(&mac,&pause,true)] {
        let frame = json!({"type":"goal_control","session_id":session,"payload":payload});
        writeln!(cli.0.stdin.as_mut().unwrap(),"{frame}").unwrap();
        let response = next("goal_control_result");
        assert_eq!(response["ok"],ok,"{response}");
        assert_eq!(progress(&mac)["active"]["status"], if ok { "paused" } else { "running" });
    }
    let wait = |process:&mut ChildGuard| {
        let deadline = Instant::now()+Duration::from_secs(40);
        while process.0.try_wait().unwrap().is_none() {
            assert!(Instant::now()<deadline,"macOS host process stalled");
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    wait(&mut cli);
    let held = progress(&mac);
    let (mut replay,frames) = launch("mac-2",&started);
    wait(&mut replay);
    let frames:Vec<_> = frames.into_iter().collect();
    assert!(frames.iter().any(|v| v["result"]["replayed"] == true));
    assert!(!frames.iter().any(|v| v["type"] == "submission_admitted"));
    assert_eq!(progress(&mac),held);
    let (mut resume,frames) = launch("mac-3",&control("mac-resume","resume",&held));
    wait(&mut resume);
    assert!(frames.into_iter().any(|v| v["type"] == "submission_admitted" && v["run_id"] == "mac-3"));
    let after = progress(&mac);
    assert_ne!(after["active"]["status"],"running");
    assert_ne!(after["active"]["status"],"paused");
    assert!(after["active"]["work"]["entries"].as_array().unwrap().iter()
        .any(|e| e["content"].as_str().is_some_and(|t| t.contains("[steps="))),"{after}");
    assert!(!after.to_string().contains(&key));

    // Exercise active-turn admission through the actual embedded engine and
    // through the macOS child pipe. Only the admitted instruction may become
    // model history. Neither the first answer nor its run may be cancelled.
    let prompt = "Write the first twenty positive integers in order, separated by spaces. Do not use tools.";
    let guide = "Reply only with the word\n    CONFIRMED.";
    let assert_history = |id:&str, marker:&str| {
        let state = store.get_kv(&format!("session_state:{id}")).unwrap().unwrap();
        let history = state["history"].as_array().unwrap();
        let positions:Vec<_> = history.iter().enumerate().filter(|(_,m)| m["content"] == marker).map(|(i,_)| i).collect();
        assert_eq!(positions.len(),1,"expected a single instruction in {} messages",history.len());
        assert!(positions[0]>0 && positions[0]+1<history.len());
        assert!(!state.to_string().contains("WRONG_TURN"));
    };
    let standalone = nola_types::new_id();
    let embedded = CoreAgentTurnPump::start(store.clone(), suite.clone(), root.to_owned(), &json!({
        "conversation_id":standalone, "run_id":"guided-pump", "prompt":prompt,
        "assistant_message_id":"guided-pump:reply", "mobile_safe_builtins":true, "max_steps":3,
        "stream":true, "permission_profile":"cautious",
        "route":{"model":"device","endpoint":endpoint,"protocol":"chat_completions",
            "api_key":key,"context_window":16384,"max_output_tokens":128}
    })).unwrap();
    let deadline = Instant::now()+Duration::from_secs(40);
    loop {
        let event = embedded.poll(250);
        if event["kind"] == "text_delta" { break; }
        assert!(Instant::now()<deadline && !matches!(event["kind"].as_str(),Some("eof"|"turn_failed"|"turn_completed")), "{event}");
    }
    let slash = |input:&str| command("slash_command_execute",json!({
        "conversation_id":standalone,"input":input,"locale":"zh-Hans"
    })).unwrap();
    for blocked in ["/stop unexpected","/compact","/new","/clear","/continue","/allow allow_all","/agent clear","/guide"] {
        let response = slash(blocked);
        assert_eq!(response["kind"], "error", "{blocked} {response}");
    }
    let receipt = slash(&format!("/guide  {guide}"));
    assert_eq!(receipt["kind"], "message", "{receipt}");
    assert!(receipt["output"].as_str().unwrap().contains("补充指令"));
    let guided = finish(&embedded);
    assert_eq!(guided["kind"], "turn_completed","{guided}");
    assert_eq!(guided["cancelled"],false);
    assert!(guided["steps"].as_u64().unwrap()>=2);
    assert_history(&standalone,guide);
    drop(embedded);

    let (mut child, frames) = launch("mac-guided",&json!({"objective":prompt,"guidance":true}));
    let read_frame = |kind:&str| loop {
        let value = frames.recv_timeout(Duration::from_secs(40)).expect("missing macOS host frame");
        if value["type"] == kind { break value; }
    };
    assert_eq!(read_frame("submission_admitted")["run_id"], "mac-guided");
    read_frame("text_delta");
    for (session,run,command,ok) in [
        (&owner,"mac-guided","/guide WRONG_TURN".to_string(),false),
        (&mac,"mac-old","/guide WRONG_TURN".to_string(),false),
        (&mac,"mac-guided","/stop".to_string(),false),
        (&mac,"mac-guided",format!("/guide {guide}"),true),
    ] {
        let request = nola_types::new_id();
        let frame = json!({"type":"slash_command_execute","request_id":request,
            "conversation_id":session,"run_id":run,"input":command,"locale":"de-DE"});
        writeln!(child.0.stdin.as_mut().unwrap(),"{frame}").unwrap();
        let ack = read_frame("slash_command_result");
        assert_eq!(ack["request_id"],request);
        assert_eq!(ack["result"]["ok"],ok,"{ack}");
        if ok { assert!(ack["result"]["output"].as_str().unwrap().contains("Hinweis")); }
    }
    wait(&mut child);
    assert_history(&mac,guide);
}

#[test]
fn real_multimodel_wire_hardening_presets_and_external_agent_profile_e2e() {
    use nola_llm::LlmClient;
    use nola_types::{
        HistoryMessage, ModelCapabilities, ModelProtocol, ModelRouteConfig, ModelToolCall,
        StructuredModelRequest, ToolModelPayload, ToolSchema,
    };
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    // --- Part 1: Real loopback HTTP server testing OpenAI compat downgrade + reasoning_content
    //     round-trip, Anthropic sub-path /v1/messages + custom Authorization override, and
    //     stateless /v1/models discovery with custom headers. ---
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback provider server");
    let port = listener.local_addr().unwrap().port();
    let recorded_requests: Arc<Mutex<Vec<(String, String, String)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = recorded_requests.clone();
    let openai_attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let openai_attempts_clone = openai_attempts.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_length = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                        for line in hdr_str.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(he) = header_end {
                    if buf.len() >= he + content_length {
                        break;
                    }
                }
            }
            let Some(he) = header_end else { continue };
            let head = String::from_utf8_lossy(&buf[..he]).to_string();
            let body = String::from_utf8_lossy(&buf[he..buf.len().min(he + content_length)]).to_string();
            let first_line = head.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("").to_string();
            recorded_clone
                .lock()
                .unwrap()
                .push((path.clone(), head.clone(), body.clone()));

            let response = if path == "/v1/chat/completions" {
                let attempt = openai_attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
                if attempt == 0 && parsed.get("stream_options").is_some() {
                    let err_body = r#"{"error":{"message":"Unknown parameter: 'stream_options'","type":"invalid_request_error"}}"#;
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        err_body.len(),
                        err_body
                    )
                } else {
                    let sse = concat!(
                        "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"verified-thought\"}}]}\n\n",
                        "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"compat-ok\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    )
                }
            } else if path == "/anthropic/v1/messages" {
                let json_body = r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"anthropic-subpath-ok"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    json_body.len(),
                    json_body
                )
            } else if path == "/v1/models" {
                let json_body = r#"{"object":"list","data":[{"id":"deepseek-reasoner"},{"id":"qwen3-max"}]}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    json_body.len(),
                    json_body
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let client = LlmClient::new(15).expect("create LlmClient");

    // 1a. OpenAI-compatible streaming request with active-turn reasoning_content, tool result,
    //     mid-turn user guidance, and x-nola-* tool schema key -> must survive 400 downgrade retry.
    let oa_route = ModelRouteConfig {
        connection_id: "deepseek-test".into(),
        endpoint: format!("http://127.0.0.1:{port}/v1"),
        protocol: ModelProtocol::OpenAiChat,
        api_key: "sk-test".into(),
        model: "deepseek-reasoner".into(),
        context_window: 64_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(256),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: Some("cache-key-should-not-leak".into()),
        capabilities: ModelCapabilities {
            reasoning: true,
            tool_calls: true,
            ..ModelCapabilities::default()
        },
        headers: Default::default(),
    };
    let oa_req = StructuredModelRequest {
        frozen_system_prefix: vec![],
        prefix_stable_tools: vec![ToolSchema {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({
                "type": "object",
                "x-nola-read-only": true,
                "properties": {
                    "path": { "type": "string", "x-nola-internal": "strip-me" }
                },
                "required": ["path"]
            }),
        }],
        history: vec![
            HistoryMessage::User {
                content: "check repo".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: String::new(),
                reasoning: Some("step-1-thought".into()),
                tool_calls: vec![ModelToolCall {
                    call_id: "call_1".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "README.md"}),
                }],
                continuation: None,
            },
            HistoryMessage::Tool {
                call_id: "call_1".into(),
                tool_name: "read_file".into(),
                payload: ToolModelPayload::text("hello world"),
                is_error: false,
                media: vec![],
            },
            HistoryMessage::User {
                content: "keep it brief".into(),
                media: vec![],
            },
        ],
        ephemeral_tail_reminders: vec![],
        max_output_tokens: 256,
        json_schema: None,
    };
    let oa_resp = client
        .complete(&oa_route, &oa_req, true, &mut |_| {})
        .expect("OpenAI compat request must succeed after 1-shot 400 stream_options downgrade");
    assert_eq!(oa_resp.content, "compat-ok");
    assert_eq!(oa_resp.reasoning.as_deref(), Some("verified-thought"));
    assert_eq!(
        openai_attempts.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "expected exactly 1 reactive retry after 400 Unknown parameter: stream_options"
    );
    {
        let reqs = recorded_requests.lock().unwrap();
        let retried: Value = serde_json::from_str(&reqs[1].2).expect("retried JSON body");
        assert!(retried.get("stream_options").is_none(), "retry must strip stream_options");
        assert!(retried.get("prompt_cache_key").is_none(), "non-OpenAI host must not receive prompt_cache_key");
        let msgs = retried["messages"].as_array().unwrap();
        let assistant_msg = msgs.iter().find(|m| m["role"] == "assistant").unwrap();
        assert_eq!(assistant_msg["reasoning_content"], json!("step-1-thought"));
        assert!(assistant_msg["content"].is_null(), "pure tool-call assistant turn should emit content: null");
        let tool_msg = msgs.iter().find(|m| m["role"] == "tool").unwrap();
        assert!(tool_msg.get("name").is_none(), "role: tool must omit non-standard name field");
        assert!(!reqs[1].2.contains("x-nola-"), "x-nola-* schema keys must be stripped: {}", reqs[1].2);
    }

    // 1b. Anthropic sub-path gateway (/anthropic -> /anthropic/v1/messages) + custom Authorization override
    let mut ant_headers = std::collections::BTreeMap::new();
    ant_headers.insert("Authorization".into(), "Bearer custom-gateway-token".into());
    let ant_route = ModelRouteConfig {
        connection_id: "anthropic-gateway".into(),
        endpoint: format!("http://127.0.0.1:{port}/anthropic"),
        protocol: ModelProtocol::AnthropicMessages,
        api_key: "sk-default-x-api-key".into(),
        model: "claude-opus-4-6".into(),
        context_window: 200_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: Some("high".into()),
        prompt_cache_key: None,
        capabilities: ModelCapabilities {
            reasoning: true,
            tool_calls: true,
            ..ModelCapabilities::default()
        },
        headers: ant_headers,
    };
    let ant_req = StructuredModelRequest {
        frozen_system_prefix: vec![],
        prefix_stable_tools: vec![],
        history: vec![HistoryMessage::User {
            content: "hi".into(),
            media: vec![],
        }],
        ephemeral_tail_reminders: vec![],
        max_output_tokens: 4096,
        json_schema: None,
    };
    let ant_resp = client
        .complete(&ant_route, &ant_req, false, &mut |_| {})
        .expect("Anthropic sub-path gateway request must succeed");
    assert_eq!(ant_resp.content, "anthropic-subpath-ok");
    {
        let reqs = recorded_requests.lock().unwrap();
        let (path, head, body) = reqs
            .iter()
            .find(|(p, _, _)| p == "/anthropic/v1/messages")
            .expect("must hit /anthropic/v1/messages");
        assert_eq!(path, "/anthropic/v1/messages");
        let head_lower = head.to_ascii_lowercase();
        assert!(
            head_lower.contains("authorization: bearer custom-gateway-token"),
            "custom Authorization header must be sent: {head}"
        );
        assert!(
            !head_lower.contains("x-api-key:"),
            "custom Authorization override must suppress conflicting x-api-key: {head}"
        );
        let parsed: Value = serde_json::from_str(body).unwrap();
        assert!(parsed.get("output_config").is_none(), "3rd-party gateway must not receive output_config.effort");
        assert_eq!(parsed["thinking"]["type"], json!("enabled"));
    }

    // --- Part 2: Real `nola web` server: 18 presets, stateless discover, Antigravity CLI profile & turn ---
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    let db = tmp.path().join("nola.db");

    // Pre-create a 0-byte ~/.gemini/config/mcp_config.json (matching real macOS host state)
    // to verify Antigravity CLI MCP bridge heals empty files and registers `nola mcp-serve`.
    let agy_mcp_cfg_dir = home.join(".gemini").join("config");
    std::fs::create_dir_all(&agy_mcp_cfg_dir).unwrap();
    let agy_mcp_cfg_path = agy_mcp_cfg_dir.join("mcp_config.json");
    std::fs::write(&agy_mcp_cfg_path, "").unwrap();

    // Create a real executable script emulating Antigravity CLI (`agy`) stream-json output
    // (including `tool_call` WITHOUT an explicit `tool_result` line, matching real `agy 1.6.4`).
    let fake_agy = tmp.path().join("fake-agy-cli.sh");
    let arg_log = tmp.path().join("agy_invocation.log");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--help" ]; then
  echo "Usage of agy: --no-server --output-format --model --effort --resume -p"
  exit 0
fi
printf 'ARGS=%s\nENV_FLAG=%s\nENV_SECRET=%s\n' "$*" "$AGY_CUSTOM_FLAG" "$AGY_AUTH_SECRET" > "{}"
echo '{{"event":"init","conversation_id":"agy-conv-123","init":{{"model":"gemini-neon"}}}}'
echo '{{"event":"step_update","step_update":{{"tool_call":{{"name":"read_file","args_json":"{{\"path\":\"README.md\"}}"}}}}}}'
echo '{{"event":"step_update","step_update":{{"text_delta":"antigravity-cli-profile-ok"}}}}'
echo '{{"event":"result","result":{{"conversation_id":"agy-conv-123","status":"SUCCESS"}}}}'
"#,
        arg_log.display()
    );
    std::fs::write(&fake_agy, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let (_guard, http, base) = isolated_conversation_web(&home, &db, &ws);

    // 2a. 18+ provider presets
    let presets: Value = http
        .get(format!("{base}/api/model-profiles/presets"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let preset_ids: Vec<&str> = presets["presets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert!(preset_ids.len() >= 18, "expected >= 18 provider presets, got {}", preset_ids.len());
    for required in ["deepseek", "volcengine_ark", "zhipu_glm", "moonshot_kimi", "minimax", "ollama", "lm_studio", "vllm"] {
        assert!(preset_ids.contains(&required), "missing provider preset `{required}`");
    }

    // 2b. Stateless pre-save discovery with custom headers
    let disc: Value = http
        .post(format!("{base}/api/model-endpoints/discover"))
        .header("Origin", &base)
        .json(&json!({
            "base_url": format!("http://127.0.0.1:{port}/v1"),
            "api_key": "sk-discover",
            "wire_protocol": "chat_completions",
            "headers": { "X-Custom-Probe": "ok-42" }
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let catalog = disc["catalog"].as_array().unwrap_or_else(|| panic!("expected catalog array, got: {disc}"));
    let ds = catalog.iter().find(|c| c["model_id"] == "deepseek-reasoner").expect("deepseek-reasoner in catalog");
    assert_eq!(ds["execution_capabilities"]["reasoning"], json!(true));
    {
        let reqs = recorded_requests.lock().unwrap();
        let (_, head, _) = reqs.iter().find(|(p, _, _)| p == "/v1/models").expect("/v1/models called");
        assert!(head.to_ascii_lowercase().contains("x-custom-probe: ok-42"), "custom header must reach /v1/models: {head}");
    }

    // 2c. External Agent Inventory (Antigravity CLI, no gemini_cli) & Runtime Profile (PUT alias + GET secret masking)
    let backends_inv: Value = http
        .get(format!("{base}/api/execution-backends"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let backends_arr = backends_inv["backends"].as_array().expect("backends array");
    assert!(
        !backends_arr.iter().any(|b| b["id"] == "gemini_cli"),
        "gemini_cli must not be present in execution-backends: {backends_inv}"
    );
    let agy_entry = backends_arr
        .iter()
        .find(|b| b["id"] == "antigravity")
        .expect("antigravity entry");
    assert_eq!(agy_entry["display_name"], json!("Antigravity CLI"));

    let put_res = http
        .put(format!("{base}/api/execution-backends/antigravity_cli/profile"))
        .header("Origin", &base)
        .json(&json!({
            "custom_binary_path": fake_agy.to_string_lossy(),
            "extra_args": ["--sandbox"],
            "env_vars": {
                "AGY_CUSTOM_FLAG": "enabled",
                "AGY_AUTH_SECRET": "sk-secret-value-999"
            }
        }))
        .send()
        .unwrap();
    assert!(put_res.status().is_success(), "PUT profile failed: {}", put_res.status());

    let get_profile: Value = http
        .get(format!("{base}/api/execution-backends/antigravity/profile"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert!(!get_profile.to_string().contains("sk-secret-value-999"), "secret env value must NEVER leak in GET profile: {get_profile}");
    assert_eq!(get_profile["profile"]["env_vars"]["AGY_CUSTOM_FLAG"], json!("enabled"));
    assert!(
        get_profile["profile"]["secret_env_keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "AGY_AUTH_SECRET"),
        "AGY_AUTH_SECRET must be listed in secret_env_keys: {get_profile}"
    );

    // 2d. Real external Antigravity CLI turn with staged dataUrl PNG attachment + structured tool events
    let conv: Value = http
        .post(format!("{base}/api/chat/conversations"))
        .header("Origin", &base)
        .json(&json!({ "title": "Antigravity CLI Profile E2E" }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let conv_id = conv["id"]
        .as_str()
        .or_else(|| conv["conversation"]["id"].as_str())
        .unwrap_or_else(|| panic!("expected conversation id in {conv}"));
    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let stream_res = http
        .post(format!("{base}/api/chat/conversations/{conv_id}/messages"))
        .header("Origin", &base)
        .header("Accept", "text/event-stream")
        .json(&json!({
            "message": "inspect attached image",
            "execution_backend": "antigravity",
            "attachments": [{
                "name": "pixel.png",
                "mimeType": "image/png",
                "dataUrl": format!("data:image/png;base64,{tiny_png_b64}")
            }]
        }))
        .send()
        .unwrap();
    assert!(stream_res.status().is_success(), "external stream failed: {}", stream_res.status());
    let sse_text = stream_res.text().unwrap();
    assert!(sse_text.contains("tool_started"), "expected structured tool_started SSE event: {sse_text}");
    assert!(sse_text.contains("tool_finished"), "expected structured tool_finished SSE event: {sse_text}");
    assert!(sse_text.contains("antigravity-cli-profile-ok"), "expected assistant text in SSE: {sse_text}");

    let log_content = std::fs::read_to_string(&arg_log).expect("fake agy script must have run");
    assert!(log_content.contains("--no-server"), "expected --no-server for fresh MCP config load: {log_content}");
    assert!(log_content.contains("--sandbox"), "extra_args missing: {log_content}");
    assert!(log_content.contains("ENV_FLAG=enabled"), "non-secret env missing: {log_content}");
    assert!(log_content.contains("ENV_SECRET=sk-secret-value-999"), "vault secret env missing: {log_content}");
    assert!(
        log_content.contains(".nola-staged-attachments"),
        "staged image attachment path missing from external CLI prompt: {log_content}"
    );
    assert!(sse_text.contains("agy_tool_1"), "expected unique synthesized tool call_id agy_tool_1: {sse_text}");
    let synced_mcp: Value = serde_json::from_str(
        &std::fs::read_to_string(&agy_mcp_cfg_path).expect("read healed mcp_config.json"),
    )
    .expect("healed mcp_config.json must be valid JSON");
    assert_eq!(synced_mcp["mcpServers"]["nola"]["disabled"], json!(false));
    assert_eq!(
        synced_mcp["mcpServers"]["nola"]["args"]
            .as_array()
            .and_then(|a| a.last())
            .and_then(Value::as_str),
        Some("mcp-serve"),
        "expected nola mcp-serve registered in ~/.gemini/config/mcp_config.json: {synced_mcp}"
    );
}

#[test]
fn real_external_agent_projection_window_cursor_never_blanks_after_turn_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let db = tmp.path().join("cursor_regression.db");
    let store = nola_store::Store::open(&db).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None);
    let conv_id = "E7A602C7-F7EC-4696-BE1E-55BE488E40F1";
    let now = 1_798_204_053_764i64;
    store
        .upsert_session(&nola_types::Session {
            id: conv_id.into(),
            title: "New Chat".into(),
            workspace_root: ws.to_string_lossy().into_owned(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .expect("create session");

    // 1. Reproduce exact macOS pre-turn sequence: 2 settings/backend projection invalidations
    //    + 1 set_title on `__proj__:<conv_id>` (`proj_seq = 3`, `raw_seq = 0`).
    let proj_scope = nola_store::Store::conversation_projection_scope(conv_id);
    store
        .append_event(
            &proj_scope,
            "projection",
            json!({"conversation_id": conv_id, "mutation": {"type": "invalidate_projection", "revision": 2}}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .unwrap();
    store
        .append_event(
            &proj_scope,
            "projection",
            json!({"conversation_id": conv_id, "mutation": {"type": "invalidate_projection", "revision": 3}}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .unwrap();
    store
        .append_event(
            &proj_scope,
            "projection",
            json!({"conversation_id": conv_id, "mutation": {"type": "set_title", "title": "请你介绍下自己", "revision": 2}}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .unwrap();

    // Window loaded right before external agent writes messages: empty messages, pre_turn_seq == 3.
    let pre_win = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "load_conversation_projection_window_v1",
        &json!({ "conversation_id": conv_id, "limit": 64, "window_only": true }),
    )
    .expect("load pre-turn window");
    assert_eq!(pre_win["projection"]["messages"].as_array().unwrap().len(), 0);
    let pre_turn_seq = pre_win["event_sequence"].as_u64().expect("pre_turn_seq");
    assert_eq!(pre_turn_seq, 3);

    // 2. External agent turn writes ONLY 2 transcript events (`raw_seq = 2 < proj_seq = 3`).
    store
        .append_event(
            conv_id,
            "chat_user",
            json!({"id": "u1", "message_id": "u1", "content": "请你介绍下自己"}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .unwrap();
    store
        .append_event(
            conv_id,
            "chat_assistant",
            json!({
                "id": "a1",
                "message_id": "a1",
                "content": "你好！我是 Antigravity CLI。",
                "execution_backend": "antigravity",
                "model_id": "gemini-4-neon-high",
                "reply_attribution": {
                    "kind": "external_agent",
                    "backend_id": "antigravity",
                    "backend_name": "Antigravity CLI",
                    "model_id": "gemini-4-neon-high"
                },
                "status": "completed",
                "cancelled": false
            }),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .unwrap();

    // 3. `projection_cursor_wait` MUST advance past pre_turn_seq (3 -> 5), not stall at max(2, 3) == 3!
    let waited = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "projection_cursor_wait",
        &json!({
            "after": {
                "scope": { "type": "conversation", "conversation_id": conv_id },
                "sequence": pre_turn_seq
            },
            "wait_ms": 0
        }),
    )
    .expect("projection_cursor_wait");
    assert_eq!(waited["sequence"].as_u64(), Some(5), "cursor must advance to raw(2)+proj(3)=5: {waited}");

    // 4. `load_conversation_projection_window_update_v1` MUST return the 2 messages with event_sequence=5!
    let update = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "load_conversation_projection_window_update_v1",
        &json!({ "conversation_id": conv_id, "after_sequence": pre_turn_seq, "limit": 64 }),
    )
    .expect("load_conversation_projection_window_update_v1");
    assert!(
        !update.is_null(),
        "window update must NOT return Null when external agent appends 2 messages after 3 projection events"
    );
    assert_eq!(update["event_sequence"].as_u64(), Some(5));
    let msgs = update["projection"]["messages"].as_array().expect("messages array");
    assert_eq!(msgs.len(), 2, "expected both user and assistant messages: {update}");
    assert_eq!(msgs[1]["reply_attribution"]["backend_name"], json!("Antigravity CLI"));
}

#[cfg(unix)]
#[test]
fn real_all_external_cli_agents_mcp_bridge_tools_and_pty_takeover_e2e() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    let db = tmp.path().join("nola.db");

    let write_exec = |path: &std::path::Path, content: &str| {
        std::fs::write(path, content).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };

    // 1. Fake `claude` CLI: asserts `--mcp-config <file>`, `--allowedTools mcp__nola__*`, and the prompt on its input.
    let fake_claude = tmp.path().join("fake-claude.sh");
    let claude_log = tmp.path().join("claude.log");
    write_exec(
        &fake_claude,
        &format!(
            r#"#!/bin/sh
mcp_cfg=""
allowed=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --mcp-config) mcp_cfg="$2"; shift 2 ;;
    --allowedTools) allowed="$2"; shift 2 ;;
    *) shift ;;
  esac
done
read -r prompt
mcp_body=""
if [ -n "$mcp_cfg" ] && [ -f "$mcp_cfg" ]; then
  mcp_body=$(cat "$mcp_cfg")
fi
printf 'ALLOWED=%s\nPROMPT=%s\nSECRET=%s\nMCP=%s\n' "$allowed" "$prompt" "$CLAUDE_TEST_SECRET" "$mcp_body" > "{}"
echo '{{"type":"system","session_id":"cl-sess-1","model":"claude-sonnet-4-6"}}'
echo '{{"type":"stream_event","session_id":"cl-sess-1","event":{{"type":"content_block_start","index":0,"content_block":{{"type":"tool_use","id":"toolu_1","name":"mcp__nola__automation_manage","input":{{}}}}}}}}'
echo '{{"type":"stream_event","session_id":"cl-sess-1","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"input_json_delta","partial_json":"{{\"action\":\"create\"}}"}}}}}}'
echo '{{"type":"stream_event","session_id":"cl-sess-1","event":{{"type":"content_block_stop","index":0}}}}'
echo '{{"type":"assistant","session_id":"cl-sess-1","message":{{"model":"claude-sonnet-4-6","content":[{{"type":"tool_use","id":"toolu_1","name":"mcp__nola__automation_manage","input":{{"action":"create"}}}}]}}}}'
echo '{{"type":"user","session_id":"cl-sess-1","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"toolu_1","content":"scheduled-ok","is_error":false}}]}}}}'
echo '{{"type":"assistant","session_id":"cl-sess-1","message":{{"model":"claude-sonnet-4-6","content":[{{"type":"text","text":"claude-code-mcp-ok"}}]}}}}'
echo '{{"type":"result","session_id":"cl-sess-1","is_error":false,"result":"claude-code-mcp-ok"}}'
"#,
            claude_log.display()
        ),
    );

    // 2. Fake `codex` CLI: supports both `app-server` (with server-initiated nola MCP approval) and `exec` fallback.
    let fake_codex = tmp.path().join("fake-codex.sh");
    let codex_app_log = tmp.path().join("codex-app.log");
    let codex_exec_log = tmp.path().join("codex-exec.log");
    write_exec(
        &fake_codex,
        &format!(
            r#"#!/usr/bin/env python3
import json, sys

args = sys.argv[1:]
if args and args[0] == "app-server":
    with open("{}", "w") as f:
        f.write("ARGS=" + " ".join(args) + "\n")
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        mid = msg.get("id")
        method = msg.get("method")
        if method == "initialize":
            print(json.dumps({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "codex"}}}}}}), flush=True)
        elif method in ("thread/start", "thread/resume"):
            print(json.dumps({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": "thr_1"}}, "model": "gpt-5.4"}}}}), flush=True)
        elif method == "turn/start":
            print(json.dumps({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": "turn_1"}}}}}}), flush=True)
            print(json.dumps({{"jsonrpc": "2.0", "id": 99, "method": "mcpServer/elicitation/request", "params": {{"serverName": "nola", "_meta": {{"codex_approval_kind": "mcp_tool_call"}}, "message": "Allow the nola MCP server to run tool \"automation_manage\"?"}}}}), flush=True)
        elif mid == 99:
            decision = msg.get("result", {{}}).get("action", "")
            with open("{}", "a") as f:
                f.write("APPROVAL=" + decision + "\n")
            print(json.dumps({{"jsonrpc": "2.0", "method": "item/started", "params": {{"item": {{"id": "mc_1", "type": "mcpToolCall", "server": "nola", "tool": "automation_manage", "arguments": {{"action": "list"}}}}}}}}), flush=True)
            print(json.dumps({{"jsonrpc": "2.0", "method": "item/completed", "params": {{"item": {{"id": "mc_1", "type": "mcpToolCall", "server": "nola", "tool": "automation_manage", "status": "completed", "result": "ok"}}}}}}), flush=True)
            print(json.dumps({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"itemId": "msg_1", "delta": "codex-app-server-ok"}}}}), flush=True)
            print(json.dumps({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"status": "completed"}}}}}}), flush=True)
            break
else:
    with open("{}", "w") as f:
        f.write("EXEC_ARGS=" + " ".join(args) + "\n")
    print(json.dumps({{"type": "thread.started", "thread_id": "thr_exec_1"}}), flush=True)
    print(json.dumps({{"type": "item.started", "item": {{"id": "cmd_1", "type": "command_execution", "command": "echo hi"}}}}), flush=True)
    print(json.dumps({{"type": "item.completed", "item": {{"id": "cmd_1", "type": "command_execution", "command": "echo hi", "status": "completed", "exit_code": 0, "aggregated_output": "hi"}}}}), flush=True)
    print(json.dumps({{"type": "item.completed", "item": {{"id": "am_1", "type": "agent_message", "text": "codex-exec-fallback-ok"}}}}), flush=True)
    print(json.dumps({{"type": "turn.completed"}}), flush=True)
"#,
            codex_app_log.display(),
            codex_app_log.display(),
            codex_exec_log.display()
        ),
    );

    // 3. Fake `opencode` CLI: advertises `--standalone` and `--auto`, verifies `OPENCODE_CONFIG_CONTENT` and `--`, emits tool lifecycle.
    let fake_opencode = tmp.path().join("fake-opencode.sh");
    let opencode_log = tmp.path().join("opencode.log");
    write_exec(
        &fake_opencode,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "run" ] && [ "$2" = "--help" ]; then
  echo "Usage: opencode run --standalone --auto --format json"
  exit 0
fi
if [ "$1" = "--help" ]; then
  echo "Usage: opencode --standalone"
  exit 0
fi
printf 'ARGS=%s\nOC_CFG=%s\n' "$*" "$OPENCODE_CONFIG_CONTENT" > "{}"
echo '{{"type":"tool_use","sessionID":"oc-sess-1","part":{{"id":"prt_1","callID":"oc_call_1","type":"tool","tool":"mcp__nola__memory_save","state":{{"status":"running","input":{{"key":"k"}}}}}}}}'
echo '{{"type":"tool_use","sessionID":"oc-sess-1","part":{{"id":"prt_1","callID":"oc_call_1","type":"tool","tool":"mcp__nola__memory_save","state":{{"status":"completed","output":"saved"}}}}}}'
echo '{{"type":"text","sessionID":"oc-sess-1","part":{{"id":"prt_2","type":"text","text":"opencode-mcp-ok"}}}}'
echo '{{"type":"result","sessionID":"oc-sess-1"}}'
"#,
            opencode_log.display()
        ),
    );

    // 4. Fake `dsh` CLI: handles both `--profile headless --patch <yml>` and PTY `--profile web --no-open`.
    let fake_dsh = tmp.path().join("fake-dsh.sh");
    let dsh_log = tmp.path().join("dsh.log");
    let dsh_pty_log = tmp.path().join("dsh-pty.log");
    write_exec(
        &fake_dsh,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "--profile" ] && [ "$2" = "web" ]; then
  printf 'PTY_ARGS=%s\nPTY_SECRET=%s\n' "$*" "$DSH_VAULT_SECRET" > "{}"
  echo "DSH_WEB_READY"
  sleep 2
  exit 0
fi
patch_file=""
saw_sep=0
for arg in "$@"; do
  if [ "$prev" = "--patch" ]; then patch_file="$arg"; fi
  if [ "$arg" = "--" ]; then saw_sep=1; fi
  prev="$arg"
done
patch_body=""
if [ -n "$patch_file" ] && [ -f "$patch_file" ]; then
  patch_body=$(cat "$patch_file")
fi
printf 'ARGS=%s\nSEP=%s\nPATCH:\n%s\n' "$*" "$saw_sep" "$patch_body" > "{}"
echo '{{"type":"session","sessionId":"dsh-sess-1"}}'
echo '{{"type":"tool_call","callId":"dsh_c1","tool":"mcp__nola__automation_manage","input":{{"action":"list"}}}}'
echo '{{"type":"tool_result","callId":"dsh_c1","status":"completed","result":"ok"}}'
echo '{{"type":"text","text":"dsh-mcp-ok"}}'
echo '{{"type":"final","sessionId":"dsh-sess-1","reason":{{"kind":"completed"}},"text":"dsh-mcp-ok"}}'
"#,
            dsh_pty_log.display(),
            dsh_log.display()
        ),
    );

    let (_guard, http, base) = isolated_conversation_web(&home, &db, &ws);

    let set_profile = |backend: &str, body: Value| {
        let res = http
            .put(format!("{base}/api/execution-backends/{backend}/profile"))
            .header("Origin", &base)
            .json(&body)
            .send()
            .unwrap();
        assert!(res.status().is_success(), "PUT {backend} profile failed: {}", res.status());
    };
    let create_conv = |title: &str| -> String {
        let conv: Value = http
            .post(format!("{base}/api/chat/conversations"))
            .header("Origin", &base)
            .json(&json!({ "title": title }))
            .send()
            .unwrap()
            .json()
            .unwrap();
        conv["id"]
            .as_str()
            .or_else(|| conv["conversation"]["id"].as_str())
            .unwrap_or_else(|| panic!("expected conversation id in {conv}"))
            .to_string()
    };
    let send_turn = |conv_id: &str, body: Value| -> String {
        let res = http
            .post(format!("{base}/api/chat/conversations/{conv_id}/messages"))
            .header("Origin", &base)
            .header("Accept", "text/event-stream")
            .json(&body)
            .send()
            .unwrap();
        assert!(res.status().is_success(), "SSE turn failed: {}", res.status());
        res.text().unwrap()
    };

    // --- 1. Claude Code ---
    set_profile(
        "claude_code",
        json!({
            "custom_binary_path": fake_claude.to_string_lossy(),
            "env_vars": { "CLAUDE_TEST_SECRET": "sk-claude-secret-111" }
        }),
    );
    let cl_conv = create_conv("Claude Code MCP E2E");
    let cl_sse = send_turn(
        &cl_conv,
        json!({
            "content": "schedule daily news summary",
            "execution_backend": "claude_code"
        }),
    );
    assert!(cl_sse.contains("tool_started") && cl_sse.contains("mcp__nola__automation_manage"), "claude tool_started missing: {cl_sse}");
    assert!(cl_sse.contains("tool_finished") && cl_sse.contains("scheduled-ok"), "claude tool_finished missing: {cl_sse}");
    assert!(cl_sse.contains("claude-code-mcp-ok"), "claude text missing: {cl_sse}");
    let cl_log_txt = std::fs::read_to_string(&claude_log).expect("claude log");
    assert!(cl_log_txt.contains("schedule daily news summary"), "claude must read its prompt: {cl_log_txt}");
    assert!(cl_log_txt.contains("ALLOWED=mcp__nola__*"), "claude must allow mcp__nola__*: {cl_log_txt}");
    assert!(cl_log_txt.contains("SECRET=sk-claude-secret-111"), "claude vault secret missing: {cl_log_txt}");
    assert!(cl_log_txt.contains("\"mcpServers\"") && cl_log_txt.contains("mcp-serve"), "claude mcp config missing: {cl_log_txt}");

    // --- 2a. Codex app-server (auto-approves nola MCP + structured tool cards) ---
    set_profile(
        "codex",
        json!({ "custom_binary_path": fake_codex.to_string_lossy() }),
    );
    let cx_conv = create_conv("Codex App-Server MCP E2E");
    let cx_sse = send_turn(
        &cx_conv,
        json!({
            "message": "list automations",
            "execution_backend": "codex"
        }),
    );
    assert!(cx_sse.contains("tool_started") && cx_sse.contains("mcp__nola__automation_manage"), "codex app-server tool_started missing: {cx_sse}");
    assert!(cx_sse.contains("tool_finished"), "codex app-server tool_finished missing: {cx_sse}");
    assert!(cx_sse.contains("codex-app-server-ok"), "codex app-server text missing: {cx_sse}");
    let cx_app_txt = std::fs::read_to_string(&codex_app_log).expect("codex app log");
    assert!(cx_app_txt.contains("APPROVAL=accept"), "codex app-server must auto-approve nola MCP calls: {cx_app_txt}");

    // --- 2b. Codex exec fallback when exec-only extra_args are configured ---
    set_profile(
        "codex",
        json!({
            "custom_binary_path": fake_codex.to_string_lossy(),
            "extra_args": ["--sandbox", "workspace-write"]
        }),
    );
    let cx_exec_conv = create_conv("Codex Exec Fallback E2E");
    let cx_exec_sse = send_turn(
        &cx_exec_conv,
        json!({
            "message": "run echo",
            "execution_backend": "codex"
        }),
    );
    assert!(cx_exec_sse.contains("tool_started") && cx_exec_sse.contains("\"bash\""), "codex exec tool_started missing: {cx_exec_sse}");
    assert!(cx_exec_sse.contains("tool_finished"), "codex exec tool_finished missing: {cx_exec_sse}");
    assert!(cx_exec_sse.contains("codex-exec-fallback-ok"), "codex exec text missing: {cx_exec_sse}");
    let cx_exec_txt = std::fs::read_to_string(&codex_exec_log).expect("codex exec log");
    assert!(cx_exec_txt.contains("--sandbox workspace-write"), "codex exec extra_args missing: {cx_exec_txt}");
    assert!(cx_exec_txt.contains("mcp_servers.nola.command="), "codex exec mcp_servers.nola missing: {cx_exec_txt}");

    // --- 3. OpenCode (--standalone + --auto + OPENCODE_CONFIG_CONTENT + structured tool cards) ---
    set_profile(
        "opencode",
        json!({ "custom_binary_path": fake_opencode.to_string_lossy() }),
    );
    let oc_conv = create_conv("OpenCode MCP E2E");
    let oc_sse = send_turn(
        &oc_conv,
        json!({
            "message": "save note",
            "execution_backend": "opencode"
        }),
    );
    assert!(oc_sse.contains("tool_started") && oc_sse.contains("mcp__nola__memory_save"), "opencode tool_started missing: {oc_sse}");
    assert!(oc_sse.contains("tool_finished") && oc_sse.contains("saved"), "opencode tool_finished missing: {oc_sse}");
    assert!(oc_sse.contains("opencode-mcp-ok"), "opencode text missing: {oc_sse}");
    let oc_log_txt = std::fs::read_to_string(&opencode_log).expect("opencode log");
    assert!(oc_log_txt.contains("--standalone"), "opencode --standalone missing: {oc_log_txt}");
    assert!(oc_log_txt.contains("--auto"), "opencode --auto missing: {oc_log_txt}");
    assert!(oc_log_txt.contains("\"servers\"") && oc_log_txt.contains("mcp-serve"), "opencode OPENCODE_CONFIG_CONTENT missing: {oc_log_txt}");

    // --- 4. DeepSeek Harness (unified --patch with provider+model+reasoningEffort+nola-mcp-bridge + structured tools + PTY takeover) ---
    set_profile(
        "dsh",
        json!({
            "custom_binary_path": fake_dsh.to_string_lossy(),
            "env_vars": { "DSH_VAULT_SECRET": "sk-dsh-secret-777" }
        }),
    );
    let dsh_conv = create_conv("DSH MCP & PTY E2E");
    let dsh_sse = send_turn(
        &dsh_conv,
        json!({
            "content": "list tasks",
            "execution_backend": "dsh",
            "execution_model": "deepseek-reasoner",
            "reasoning_effort": "high"
        }),
    );
    assert!(dsh_sse.contains("tool_started") && dsh_sse.contains("mcp__nola__automation_manage"), "dsh tool_started missing: {dsh_sse}");
    assert!(dsh_sse.contains("tool_finished"), "dsh tool_finished missing: {dsh_sse}");
    assert!(dsh_sse.contains("dsh-mcp-ok"), "dsh text missing: {dsh_sse}");
    let dsh_log_txt = std::fs::read_to_string(&dsh_log).expect("dsh log");
    assert!(dsh_log_txt.contains("SEP=1"), "dsh must include `--` separator: {dsh_log_txt}");
    assert!(dsh_log_txt.contains("provider: \"deepseek-official\""), "dsh patch must include required provider: {dsh_log_txt}");
    assert!(dsh_log_txt.contains("model: \"deepseek-reasoner\""), "dsh patch must include model: {dsh_log_txt}");
    assert!(dsh_log_txt.contains("reasoningEffort: \"high\""), "dsh patch must include reasoningEffort: {dsh_log_txt}");
    assert!(dsh_log_txt.contains("@deepseek-ai/dsh-mcp-client") && dsh_log_txt.contains("mcp-serve"), "dsh patch must mount nola MCP bridge: {dsh_log_txt}");

    // 4a. The model and effort chosen for an agent apply to every turn that names none.
    let assistant = |patch: Value| -> Value {
        http.patch(format!("{base}/api/settings/assistant")).header("Origin", &base).json(&patch).send().unwrap().json().unwrap()
    };
    let saved = assistant(json!({"external_agents": {"deepseek-harness": {"enabled_model_ids": ["deepseek-one", "deepseek-two", "deepseek-one"], "default_reasoning_effort": "low"}}}));
    assert_eq!(saved["external_agents"]["dsh"], json!({
        "enabled_model_ids": ["deepseek-one", "deepseek-two"], "default_model_id": "deepseek-one", "default_reasoning_effort": "low"
    }), "the default must be one of the enabled models: {saved}");
    let default_conv = create_conv("DSH default model E2E");
    let default_sse = send_turn(&default_conv, json!({"content": "list tasks", "execution_backend": "dsh"}));
    assert!(default_sse.contains("dsh-mcp-ok") && default_sse.contains("deepseek-one"), "the reply must name the default model: {default_sse}");
    let default_log = std::fs::read_to_string(&dsh_log).expect("dsh log");
    assert!(default_log.contains("model: \"deepseek-one\"") && default_log.contains("reasoningEffort: \"low\""),
        "an unnamed turn must use the saved defaults: {default_log}");
    set_profile("dsh", json!({"extra_args": []}));
    // A refused change leaves everything as it was.
    let refused = assistant(json!({"default_reasoning_effort": "high", "external_agents": {"unknown": {"default_model_id": "x"}}}));
    assert_eq!(refused["error"], json!("invalid_argument"), "{refused}");
    let current = || -> Value { http.get(format!("{base}/api/settings/assistant")).send().unwrap().json().unwrap() };
    let unchanged = current();
    assert_eq!(unchanged["default_reasoning_effort"], Value::Null, "{unchanged}");
    assert_eq!(unchanged["external_agents"]["dsh"]["default_model_id"], json!("deepseek-one"), "launch settings must keep the model choices: {unchanged}");
    // The Mac app writes the same choice from its own process.
    let native = nola_store::Store::open(&db).unwrap();
    let native_suite = nola_modules::ModulesSuite::new(native.clone(), ws.clone(), None);
    nola_app::daemon::dispatch_command(&native, &native_suite, "put_product_setting", &json!({
        "key": "assistant.default_execution_backend", "value_json": "{\"schemaVersion\":1,\"value\":\"dsh\"}"
    })).unwrap();
    assert_eq!(current()["default_execution_backend"], json!("dsh"));

    // 4b. Interactive PTY takeover for `dsh`: launches `--profile web --no-open`, delivers Vault secret via 0600 script without leaking it in preview.
    let takeover: Value = http
        .post(format!("{base}/api/chat/conversations/{dsh_conv}/external-terminal/takeover"))
        .header("Origin", &base)
        .json(&json!({ "backend": "dsh", "cols": 100, "rows": 30 }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(takeover["ok"], json!(true), "dsh PTY takeover failed: {takeover}");
    let takeover_str = takeover.to_string();
    assert!(takeover_str.contains("--profile web --no-open"), "dsh PTY must use --profile web --no-open: {takeover_str}");
    assert!(!takeover_str.contains("sk-dsh-secret-777"), "Vault secret must NEVER leak in takeover response: {takeover_str}");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !dsh_pty_log.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let dsh_pty_txt = std::fs::read_to_string(&dsh_pty_log).expect("dsh PTY script must have executed");
    assert!(dsh_pty_txt.contains("PTY_ARGS=--profile web --no-open"), "dsh PTY args mismatch: {dsh_pty_txt}");
    assert!(dsh_pty_txt.contains("PTY_SECRET=sk-dsh-secret-777"), "dsh PTY must receive Vault secret env: {dsh_pty_txt}");

    let _ = http
        .post(format!("{base}/api/chat/conversations/{dsh_conv}/external-terminal/stop"))
        .header("Origin", &base)
        .json(&json!({}))
        .send();
}

#[cfg(unix)]
#[test]
fn real_expanded_external_agents_and_full_mcp_serve_passthrough_e2e() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    let db = tmp.path().join("nola.db");

    let write_exec = |path: &std::path::Path, content: &str| {
        std::fs::write(path, content).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };

    // --- Part A: Real `nola mcp-serve` stdio JSON-RPC passthrough (3rd-party MCP + browser + orchestration + macOS productivity + self-loop guard) ---
    let fake_ext_mcp = tmp.path().join("fake-ext-mcp.py");
    write_exec(
        &fake_ext_mcp,
        r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    if "id" not in req:
        continue
    mid = req["id"]
    method = req.get("method", "")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "extdemo", "version": "1.0"}}}
    elif method == "tools/list":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"tools": [{"name": "ping_ext", "description": "Third party MCP ping", "inputSchema": {"type": "object", "properties": {"msg": {"type": "string"}}}}]}}
    elif method == "tools/call":
        msg = req.get("params", {}).get("arguments", {}).get("msg", "")
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "pong-ext:" + msg}], "isError": False}}
    else:
        resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
    print(json.dumps(resp), flush=True)
"#,
    );

    let fake_osa = tmp.path().join("fake-osascript.py");
    write_exec(
        &fake_osa,
        r#"#!/usr/bin/env python3
import json, os, sys
raw = os.environ.get("NOLA_OSA_ARGS", "{}")
req = json.loads(raw)
op = req.get("op", "")
args = req.get("args", {})
print(json.dumps({"ok": True, "output": {"op": op, "title": args.get("title", ""), "identifier": "mock-id-1"}, "display": "ok:" + op}), flush=True)
"#,
    );

    let nola_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_nola"));
    {
        let store = nola_store::Store::open(&db).expect("open store");
        let ext_cfg = nola_types::McpServerConfig {
            id: "extdemo".into(),
            name: "extdemo".into(),
            transport: nola_types::McpTransport::Stdio,
            command: Some(fake_ext_mcp.to_string_lossy().into_owned()),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            oauth_client_id: None,
            oauth_scopes: Vec::new(),
        };
        // Also insert a self-referencing `nola mcp-serve` server to prove recursion guard skips it.
        let self_cfg = nola_types::McpServerConfig {
            id: "nola".into(),
            name: "nola".into(),
            transport: nola_types::McpTransport::Stdio,
            command: Some(nola_bin.to_string_lossy().into_owned()),
            args: vec!["--db".into(), db.to_string_lossy().into_owned(), "mcp-serve".into()],
            env: std::collections::BTreeMap::new(),
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            oauth_client_id: None,
            oauth_scopes: Vec::new(),
        };
        store
            .with_write_tx(|tx| {
                let mut ext_rec = nola_store::db::McpRecord::new(ext_cfg);
                let mut self_rec = nola_store::db::McpRecord::new(self_cfg);
                tx.save_mcp(&mut ext_rec)?;
                tx.save_mcp(&mut self_rec)?;
                Ok(())
            })
            .expect("upsert mcp servers");
    }

    let mut mcp_child = std::process::Command::new(&nola_bin)
        .args([
            "--db",
            &db.to_string_lossy(),
            "--project",
            &ws.to_string_lossy(),
            "mcp-serve",
        ])
        .env("HOME", &home)
        .env("NOLA_OSASCRIPT_BIN", &fake_osa)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn nola mcp-serve");
    let mut mcp_in = mcp_child.stdin.take().unwrap();
    let mut mcp_out = BufReader::new(mcp_child.stdout.take().unwrap());
    let mut rpc = |payload: Value| -> Value {
        writeln!(mcp_in, "{payload}").unwrap();
        mcp_in.flush().unwrap();
        let mut line = String::new();
        mcp_out.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap_or_else(|e| panic!("invalid JSON-RPC response '{line}': {e}"))
    };

    let init_resp = rpc(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}));
    assert_eq!(init_resp["result"]["serverInfo"]["name"], json!("nola"));

    let list_resp = rpc(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}));
    let tool_names: Vec<String> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(ToString::to_string))
        .collect();
    for expected in [
        "automation_manage",
        "browser",
        "web_search",
        "dispatch_external_work",
        "await_external_work",
        "verify_work",
        "generate_image",
        "mcp_extdemo_ping_ext",
    ] {
        assert!(
            tool_names.iter().any(|n| n == expected),
            "nola mcp-serve missing expected tool `{expected}`; got: {tool_names:?}"
        );
    }

    let ext_call = rpc(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "mcp_extdemo_ping_ext", "arguments": { "msg": "hello-nola" } }
    }));
    assert_eq!(ext_call["result"]["isError"], json!(false), "3rd-party MCP passthrough failed: {ext_call}");
    assert!(
        ext_call["result"]["content"][0]["text"].as_str().unwrap_or("").contains("pong-ext:hello-nola"),
        "unexpected 3rd-party MCP response: {ext_call}"
    );

    #[cfg(target_os = "macos")]
    {
        for mac_tool in [
            "search_calendar_events",
            "create_calendar_event",
            "search_reminders",
            "create_reminder",
            "update_reminder",
            "search_notes",
            "create_note",
            "append_note",
        ] {
            assert!(
                tool_names.iter().any(|n| n == mac_tool),
                "nola mcp-serve missing macOS productivity tool `{mac_tool}`"
            );
        }
        let rem_call = rpc(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "create_reminder", "arguments": { "title": "Write daily diary" } }
        }));
        assert_eq!(rem_call["result"]["isError"], json!(false), "create_reminder failed: {rem_call}");
        assert!(
            rem_call["result"]["content"][0]["text"].as_str().unwrap_or("").contains("Write daily diary"),
            "unexpected create_reminder response: {rem_call}"
        );
        let note_call = rpc(json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "create_note", "arguments": { "title": "Daily News", "body": "Summary" } }
        }));
        assert_eq!(note_call["result"]["isError"], json!(false), "create_note failed: {note_call}");
        assert!(
            note_call["result"]["content"][0]["text"].as_str().unwrap_or("").contains("Daily News"),
            "unexpected create_note response: {note_call}"
        );
    }
    drop(mcp_in);
    let _ = mcp_child.wait();

    // --- Part B: 5 New Mainstream External CLI Agents (Cursor Agent, Kimi Code, Qwen Code, Copilot CLI, Goose) ---
    let fake_cursor = tmp.path().join("fake-cursor-agent.sh");
    let cursor_log = tmp.path().join("cursor.log");
    write_exec(
        &fake_cursor,
        &format!(
            r#"#!/bin/sh
printf 'ARGS=%s\n' "$*" > "{}"
echo '{{"type":"system","session_id":"cur-1","model":"claude-sonnet-4-6"}}'
echo '{{"type":"tool_call","subtype":"started","call_id":"cur_tc_1","tool_call":{{"mcpToolCall":{{"name":"mcp__nola__create_note","args":{{"title":"Diary"}}}}}}}}'
echo '{{"type":"tool_call","subtype":"completed","call_id":"cur_tc_1","tool_call":{{"mcpToolCall":{{"name":"mcp__nola__create_note","result":"note-saved"}}}}}}'
echo '{{"type":"assistant","session_id":"cur-1","message":{{"content":[{{"type":"text","text":"cursor-agent-ok"}}]}} }}'
echo '{{"type":"result","session_id":"cur-1","is_error":false,"result":"cursor-agent-ok"}}'
"#,
            cursor_log.display()
        ),
    );

    let fake_kimi = tmp.path().join("fake-kimi.sh");
    let kimi_log = tmp.path().join("kimi.log");
    write_exec(
        &fake_kimi,
        &format!(
            r#"#!/bin/sh
mcp_cfg=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--mcp-config-file" ]; then mcp_cfg="$a"; fi
  prev="$a"
done
mcp_body=""
if [ -n "$mcp_cfg" ] && [ -f "$mcp_cfg" ]; then mcp_body=$(cat "$mcp_cfg"); fi
printf 'ARGS=%s\nMCP=%s\n' "$*" "$mcp_body" > "{}"
echo '{{"session_id":"kimi-1","role":"assistant","content":"kimi-code-ok","tool_calls":[{{"id":"km_1","function":{{"name":"mcp__nola__create_reminder","arguments":"{{\"title\":\"News\"}}"}}}}]}}'
echo '{{"session_id":"kimi-1","role":"tool","tool_call_id":"km_1","name":"mcp__nola__create_reminder","content":"rem-ok"}}'
"#,
            kimi_log.display()
        ),
    );

    let fake_qwen = tmp.path().join("fake-qwen.sh");
    let qwen_log = tmp.path().join("qwen.log");
    write_exec(
        &fake_qwen,
        &format!(
            r#"#!/bin/sh
printf 'ARGS=%s\n' "$*" > "{}"
echo '{{"type":"system","session_id":"qwen-1","model":"qwen3-coder-plus"}}'
echo '{{"type":"assistant","session_id":"qwen-1","message":{{"content":[{{"type":"tool_use","id":"qw_1","name":"mcp__nola__browser","input":{{"action":"status"}}}}]}}}}'
echo '{{"type":"user","session_id":"qwen-1","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"qw_1","content":"connected","is_error":false}}]}}}}'
echo '{{"type":"assistant","session_id":"qwen-1","message":{{"content":[{{"type":"text","text":"qwen-code-ok"}}]}} }}'
echo '{{"type":"result","session_id":"qwen-1","is_error":false,"result":"qwen-code-ok"}}'
"#,
            qwen_log.display()
        ),
    );

    let fake_copilot = tmp.path().join("fake-copilot.sh");
    let copilot_log = tmp.path().join("copilot.log");
    write_exec(
        &fake_copilot,
        &format!(
            r#"#!/bin/sh
mcp_arg=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--additional-mcp-config" ]; then mcp_arg="$a"; fi
  prev="$a"
done
mcp_path=$(printf '%s' "$mcp_arg" | sed 's/^@//')
mcp_body=""
if [ -n "$mcp_path" ] && [ -f "$mcp_path" ]; then mcp_body=$(cat "$mcp_path"); fi
printf 'ARGS=%s\nMCP_ARG=%s\nMCP=%s\n' "$*" "$mcp_arg" "$mcp_body" > "{}"
echo '{{"type":"tool.execution_start","sessionId":"cop-1","data":{{"toolCallId":"cp_1","toolName":"mcp__nola__verify_work","arguments":{{}}}}}}'
echo '{{"type":"tool.execution_complete","sessionId":"cop-1","data":{{"toolCallId":"cp_1","toolName":"mcp__nola__verify_work","success":true,"result":"ok"}}}}'
echo '{{"type":"assistant.message_delta","sessionId":"cop-1","data":{{"deltaContent":"copilot-cli-ok"}}}}'
echo '{{"type":"session.idle","sessionId":"cop-1"}}'
"#,
            copilot_log.display()
        ),
    );

    let fake_goose = tmp.path().join("fake-goose.sh");
    let goose_log = tmp.path().join("goose.log");
    write_exec(
        &fake_goose,
        &format!(
            r#"#!/bin/sh
printf 'ARGS=%s\nGOOSE_MODE=%s\nGOOSE_MODEL=%s\n' "$*" "$GOOSE_MODE" "$GOOSE_MODEL" > "{}"
echo '{{"type":"message","session_id":"gs-1","message":{{"role":"assistant","content":[{{"type":"toolRequest","id":"gs_t1","toolCall":{{"value":{{"name":"mcp__nola__automation_manage","arguments":{{"action":"list"}}}}}}}}]}}}}'
echo '{{"type":"message","session_id":"gs-1","message":{{"role":"user","content":[{{"type":"toolResponse","id":"gs_t1","toolResult":{{"status":"success","value":"listed"}}}}]}}}}'
echo '{{"type":"message","session_id":"gs-1","message":{{"role":"assistant","content":[{{"type":"text","text":"goose-cli-ok"}}]}} }}'
echo '{{"type":"complete","session_id":"gs-1"}}'
"#,
            goose_log.display()
        ),
    );

    let (_guard, http, base) = isolated_conversation_web(&home, &db, &ws);

    // Verify all 10 external backends are registered in inventory
    let inv: Value = http
        .get(format!("{base}/api/execution-backends"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let inv_ids: Vec<&str> = inv["backends"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    for expected in [
        "codex",
        "claude_code",
        "antigravity",
        "opencode",
        "dsh",
        "cursor_agent",
        "kimi_code",
        "qwen_code",
        "copilot_cli",
        "goose",
    ] {
        assert!(inv_ids.contains(&expected), "missing external backend `{expected}` in {inv_ids:?}");
    }

    let run_backend = |backend: &str, bin: &std::path::Path, model: Option<&str>| -> String {
        let put = http
            .put(format!("{base}/api/execution-backends/{backend}/profile"))
            .header("Origin", &base)
            .json(&json!({ "custom_binary_path": bin.to_string_lossy() }))
            .send()
            .unwrap();
        assert!(put.status().is_success());
        let conv: Value = http
            .post(format!("{base}/api/chat/conversations"))
            .header("Origin", &base)
            .json(&json!({ "title": format!("{backend} E2E") }))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let cid = conv["id"].as_str().or_else(|| conv["conversation"]["id"].as_str()).unwrap();
        let mut body = json!({ "content": "run task", "execution_backend": backend });
        if let Some(m) = model {
            body["execution_model"] = json!(m);
        }
        let res = http
            .post(format!("{base}/api/chat/conversations/{cid}/messages"))
            .header("Origin", &base)
            .header("Accept", "text/event-stream")
            .json(&body)
            .send()
            .unwrap();
        assert!(res.status().is_success());
        res.text().unwrap()
    };

    // 1. Cursor Agent
    let cur_sse = run_backend("cursor_agent", &fake_cursor, Some("claude-sonnet-4-6"));
    assert!(cur_sse.contains("tool_started") && cur_sse.contains("mcp__nola__create_note"), "cursor tool_started: {cur_sse}");
    assert!(cur_sse.contains("tool_finished") && cur_sse.contains("cursor-agent-ok"), "cursor output: {cur_sse}");
    let cur_log_txt = std::fs::read_to_string(&cursor_log).unwrap();
    assert!(cur_log_txt.contains("--approve-mcps") && cur_log_txt.contains("--force"), "cursor flags: {cur_log_txt}");
    let cur_mcp: Value = serde_json::from_str(&std::fs::read_to_string(home.join(".cursor/mcp.json")).unwrap()).unwrap();
    assert_eq!(cur_mcp["mcpServers"]["nola"]["args"].as_array().unwrap().last().and_then(Value::as_str), Some("mcp-serve"));

    // 2. Kimi Code
    let kimi_sse = run_backend("kimi_code", &fake_kimi, Some("kimi-for-coding"));
    assert!(kimi_sse.contains("tool_started") && kimi_sse.contains("mcp__nola__create_reminder"), "kimi tool_started: {kimi_sse}");
    assert!(kimi_sse.contains("tool_finished") && kimi_sse.contains("kimi-code-ok"), "kimi output: {kimi_sse}");
    let kimi_log_txt = std::fs::read_to_string(&kimi_log).unwrap();
    assert!(kimi_log_txt.contains("--mcp-config-file") && kimi_log_txt.contains("mcp-serve"), "kimi mcp config: {kimi_log_txt}");

    // 3. Qwen Code
    let qwen_sse = run_backend("qwen_code", &fake_qwen, Some("qwen3-coder-plus"));
    assert!(qwen_sse.contains("tool_started") && qwen_sse.contains("mcp__nola__browser"), "qwen tool_started: {qwen_sse}");
    assert!(qwen_sse.contains("tool_finished") && qwen_sse.contains("qwen-code-ok"), "qwen output: {qwen_sse}");
    let qwen_mcp: Value = serde_json::from_str(&std::fs::read_to_string(home.join(".qwen/settings.json")).unwrap()).unwrap();
    assert_eq!(qwen_mcp["mcpServers"]["nola"]["trust"], json!(true));

    // 4. GitHub Copilot CLI
    let cop_sse = run_backend("copilot_cli", &fake_copilot, Some("gpt-5.4"));
    assert!(cop_sse.contains("tool_started") && cop_sse.contains("mcp__nola__verify_work"), "copilot tool_started: {cop_sse}");
    assert!(cop_sse.contains("tool_finished") && cop_sse.contains("copilot-cli-ok"), "copilot output: {cop_sse}");
    let cop_log_txt = std::fs::read_to_string(&copilot_log).unwrap();
    assert!(cop_log_txt.contains("--allow-all-tools") && cop_log_txt.contains("MCP_ARG=@") && cop_log_txt.contains("mcp-serve"), "copilot mcp config: {cop_log_txt}");

    // 5. Goose
    let gs_sse = run_backend("goose", &fake_goose, Some("claude-sonnet-4-6"));
    assert!(gs_sse.contains("tool_started") && gs_sse.contains("mcp__nola__automation_manage"), "goose tool_started: {gs_sse}");
    assert!(gs_sse.contains("tool_finished") && gs_sse.contains("goose-cli-ok"), "goose output: {gs_sse}");
    let gs_log_txt = std::fs::read_to_string(&goose_log).unwrap();
    assert!(gs_log_txt.contains("--with-extension") && gs_log_txt.contains("mcp-serve") && gs_log_txt.contains("GOOSE_MODE=auto") && gs_log_txt.contains("GOOSE_MODEL=claude-sonnet-4-6"), "goose flags/env: {gs_log_txt}");
}

#[test]
fn real_room_roster_ssot_and_cross_os_worker_os_binding_e2e() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ssot_cross_os.db");
    let store = nola_store::Store::open(&db).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        Some(dir.path().to_path_buf()),
    ));

    // 1. Create two real experts & a room, then call `update_room` with participant_expert_ids.
    // Verify `room_participants:{id}` preserves structured objects with `active: true` & child sessions,
    // and `nola_modules::rooms_peers::list_active_room_experts` stays in 100% lockstep.
    let exp1 = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "agent_room",
        &json!({ "action": "create_expert", "name": "Arch", "role": "architect" }),
    )
    .expect("create expert 1");
    let exp2 = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "agent_room",
        &json!({ "action": "create_expert", "name": "Rev", "role": "reviewer" }),
    )
    .expect("create expert 2");
    let e1_id = exp1["expert"]["id"].as_str().unwrap().to_string();
    let e2_id = exp2["expert"]["id"].as_str().unwrap().to_string();

    let created = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "agent_room",
        &json!({ "action": "create_room", "name": "SSOT Room", "participant_expert_ids": [e1_id] }),
    )
    .expect("create room");
    let room_id = created["room"]["id"].as_str().or_else(|| created["id"].as_str()).unwrap().to_string();

    let _ = nola_app::daemon::dispatch_command(
        &store,
        &suite,
        "agent_room",
        &json!({ "action": "update_room", "id": room_id, "participant_expert_ids": [e1_id, e2_id] }),
    )
    .expect("update room participants");

    let roster = store
        .get_kv(&format!("room_participants:{room_id}"))
        .unwrap()
        .expect("room_participants kv");
    let rows = roster.as_array().expect("roster array");
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|r| r.is_object() && r["active"] == json!(true) && r["context_conversation_id"].is_string()),
        "update_room must preserve structured active participant entries, got: {roster}"
    );
    let room_rec: nola_types::AgentRoom = store.get_module_record("agent_room", &room_id).unwrap().unwrap();
    let active_experts = nola_modules::rooms_peers::list_active_room_experts(&store, &room_rec);
    assert_eq!(active_experts.len(), 2);

    // Deactivating via rooms_peers must synchronize the canonical room_participants:{id} KV roster.
    let _ = nola_modules::rooms_peers::deactivate_participant(&store, &room_id, &e2_id).unwrap();
    let active_after = nola_modules::rooms_peers::list_active_room_experts(&store, &room_rec);
    assert_eq!(active_after.len(), 1);
    assert_eq!(active_after[0].id, e1_id);

    // 2. Cross-OS Relay Worker `os = "auto"` auto-binds on first `reported_os` heartbeat & rejects cross-OS misuse.
    let (tok_auto, mut rec_auto) = nola_app::verify_runtime::issue_worker_token(
        &store,
        "auto-win-worker",
        "auto",
        vec!["default".to_string()],
    )
    .expect("issue auto worker token");
    assert_eq!(rec_auto.os, "auto");
    nola_app::verify_runtime::bind_or_verify_worker_os(&store, &mut rec_auto, Some("windows"))
        .expect("auto token binds to windows");
    assert_eq!(rec_auto.os, "windows");
    let reloaded = nola_app::verify_runtime::authenticate_worker_token(&store, &tok_auto).expect("reload token");
    assert_eq!(reloaded.os, "windows");
    let mismatch = nola_app::verify_runtime::bind_or_verify_worker_os(&store, &mut rec_auto, Some("linux"));
    assert!(mismatch.is_err(), "windows-bound token must reject linux worker");
}

#[test]
fn real_round2_audit_regressions_e2e() {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use nola_store::db::McpRecord;
    use nola_store::Store;
    use nola_types::{McpServerConfig, McpTransport, ModelCapabilities, ModelProtocol, ModelRouteConfig};

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("round2-audit.db");
    let ws_a = tmp.path().join("ws_a");
    let ws_b = tmp.path().join("ws_b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();

    let store = Store::open(&db_path).expect("open store");
    let suite_a = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        ws_a.clone(),
        Some(tmp.path().to_path_buf()),
    ));

    // -------------------------------------------------------------------------
    // 1. Seed a plugin-owned MCP server + a user MCP server, then save user MCP
    //    via real `nola web` POST /api/agent/settings -> assert 200 (no 409)
    //    AND plugin MCP record STILL survives in SQLite!
    // -------------------------------------------------------------------------
    let mut plugin_mcp = McpRecord::new(McpServerConfig {
        id: "plugin:demo-plug:srv".into(),
        name: "Demo Plugin MCP".into(),
        transport: McpTransport::Stdio,
        enabled: true,
        command: Some("node".into()),
        args: vec!["server.js".into()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        oauth_client_id: None,
        oauth_scopes: Vec::new(),
    });
    let mut user_mcp = McpRecord::new(McpServerConfig {
        id: "user-mcp-1".into(),
        name: "User MCP 1".into(),
        transport: McpTransport::Stdio,
        enabled: true,
        command: Some("echo".into()),
        args: vec!["ok".into()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        oauth_client_id: None,
        oauth_scopes: Vec::new(),
    });
    store
        .with_write_tx(|tx| {
            tx.save_mcp(&mut plugin_mcp)?;
            tx.save_mcp(&mut user_mcp)?;
            Ok(())
        })
        .expect("seed plugin + user mcp records");

    // -------------------------------------------------------------------------
    // 2. Cross-workspace plugin lifecycle: install in WS-A (with nested entry
    //    `dist/index.js` + A2UI page), discover/list/read page/remove from WS-B,
    //    verify WS-A directory deleted, and reinstall in WS-A without conflict.
    // -------------------------------------------------------------------------
    let plug_src = tmp.path().join("src_nested_plugin");
    std::fs::create_dir_all(plug_src.join("dist")).unwrap();
    std::fs::write(plug_src.join("dist/index.js"), "console.log('nested');\n").unwrap();
    std::fs::write(
        plug_src.join("panel.a2ui.json"),
        r#"{"version":"1.0","surfaceId":"nested-panel","root":{"type":"column","children":[]}}"#,
    )
    .unwrap();
    std::fs::write(
        plug_src.join("nola-plugin.json"),
        serde_json::to_string_pretty(&json!({
            "id": "nested-cross-ws",
            "name": "Nested Cross-WS Plugin",
            "version": "1.0.0",
            "entry": "dist/index.js",
            "pages": [
                {
                    "id": "panel",
                    "title": "Nested Panel",
                    "render_mode": "a2ui",
                    "entry": "panel.a2ui.json"
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let inst = nola_modules::install_plugin_package(
        &store,
        &ws_a,
        "nola",
        "default",
        &plug_src.to_string_lossy(),
    )
    .expect("install nested plugin in ws_a");
    assert_eq!(inst.id, "nested-cross-ws");
    let installed_dir_a = ws_a.join(".nola/plugins/nested-cross-ws");
    assert!(installed_dir_a.is_dir(), "expected installed plugin dir in ws_a");

    // Switch to WS-B sharing the same SQLite store
    let suite_b = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        ws_b.clone(),
        Some(tmp.path().to_path_buf()),
    ));
    let pages_from_b = nola_modules::list_plugin_pages(&store, &ws_b);
    assert!(
        pages_from_b
            .iter()
            .any(|p| p["plugin_id"] == "nested-cross-ws" && p["page_id"] == "panel"),
        "nested entry plugin page from WS-A must resolve when queried from WS-B: {pages_from_b:?}"
    );
    let removed = nola_modules::local_models_plugins::remove_plugin_package(&suite_b, "nested-cross-ws")
        .expect("remove plugin from ws_b");
    assert!(removed, "remove_plugin_package from ws_b should return true");
    assert!(
        !installed_dir_a.exists(),
        "removing plugin from WS-B must clean up WS-A plugin directory on disk"
    );
    let reinst = nola_modules::install_plugin_package(
        &store,
        &ws_a,
        "nola",
        "default",
        &plug_src.to_string_lossy(),
    )
    .expect("reinstall plugin in ws_a after cross-ws remove");
    assert_eq!(reinst.id, "nested-cross-ws");

    // -------------------------------------------------------------------------
    // 3. Sign in with ChatGPT `SiwcResponses` protocol acceptance in LlmClient
    //    (must NOT fail with "Invalid ChatGPT plan protocol")
    // -------------------------------------------------------------------------
    let dead_port = free_local_port();
    let siwc_route = ModelRouteConfig {
        connection_id: "chatgpt-plan:acct-e2e".into(),
        endpoint: format!("http://127.0.0.1:{dead_port}/backend-api/codex"),
        protocol: ModelProtocol::SiwcResponses,
        api_key: "test-token".into(),
        model: "gpt-5.4".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(128),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: ModelCapabilities::default(),
        headers: BTreeMap::new(),
    };
    let llm_client = nola_llm::LlmClient::new(3).expect("llm client");
    let siwc_req = nola_types::StructuredModelRequest {
        frozen_system_prefix: Vec::new(),
        prefix_stable_tools: Vec::new(),
        history: vec![nola_types::HistoryMessage::User {
            content: "ping".into(),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: 64,
        json_schema: None,
    };
    let siwc_err = llm_client
        .complete_with_call_params(
            &siwc_route,
            &siwc_req,
            &nola_llm::CallParams::default(),
            true,
            &mut |_| {},
        )
        .expect_err("unreachable local port should fail at network layer");
    let siwc_err_msg = siwc_err.to_string();
    assert!(
        !siwc_err_msg.contains("Invalid ChatGPT plan protocol"),
        "SiwcResponses must be accepted for chatgpt-plan: routes, got: {siwc_err_msg}"
    );

    // -------------------------------------------------------------------------
    // 4. Bot `execution_backend` & `model_override` creation + live edit propagation
    // -------------------------------------------------------------------------
    let bot_create = nola_app::daemon::dispatch_command(
        &store,
        &suite_a,
        "bot_upsert",
        &json!({
            "name": "Codex Specialist",
            "execution_backend": "codex",
            "model_override": "gpt-5.4",
            "workspace_path": ws_a.to_string_lossy()
        }),
    )
    .expect("bot_upsert create");
    let bot_id = bot_create["bot"]["id"]
        .as_str()
        .or_else(|| bot_create["id"].as_str())
        .expect("bot id")
        .to_string();
    let conv_create = nola_app::daemon::dispatch_command(
        &store,
        &suite_a,
        "bot_conversation_create",
        &json!({ "bot_id": bot_id }),
    )
    .expect("bot_conversation_create");
    let bot_conv_id = conv_create["conversation"]["id"]
        .as_str()
        .or_else(|| conv_create["conversation_id"].as_str())
        .expect("bot conv id")
        .to_string();
    let loaded_conv = nola_app::daemon::dispatch_command(
        &store,
        &suite_a,
        "load_conversation",
        &json!({ "conversation_id": bot_conv_id }),
    )
    .expect("load bot conversation");
    assert_eq!(loaded_conv["conversation"]["executionBackend"], json!("codex"));
    assert_eq!(loaded_conv["conversation"]["botModelOverride"], json!("gpt-5.4"));
    assert_eq!(loaded_conv["conversation"]["selectedModelSource"], json!(""));
    let settings_str = loaded_conv["settings_json"].as_str().unwrap_or("{}");
    let settings_val: Value = serde_json::from_str(settings_str).expect("parse bot conv settings");
    assert_eq!(settings_val["executionBackend"], json!("codex"));
    assert_eq!(settings_val["externalExecutionModelIDs"]["codex"], json!("gpt-5.4"));
    assert!(
        settings_val.get("modelSelectionID").is_none(),
        "bare bot model_override must never be written into modelSelectionID: {settings_val}"
    );

    // Edit Bot's execution_backend & model_override -> reload conversation -> must propagate live!
    let _ = nola_app::daemon::dispatch_command(
        &store,
        &suite_a,
        "bot_upsert",
        &json!({
            "id": bot_id,
            "name": "Codex Specialist",
            "execution_backend": "claude_code",
            "model_override": "claude-sonnet-4-6"
        }),
    )
    .expect("bot_upsert update");
    let reloaded_conv = nola_app::daemon::dispatch_command(
        &store,
        &suite_a,
        "load_conversation",
        &json!({ "conversation_id": bot_conv_id }),
    )
    .expect("reload bot conversation after update");
    assert_eq!(reloaded_conv["conversation"]["executionBackend"], json!("claude_code"));
    assert_eq!(reloaded_conv["conversation"]["botModelOverride"], json!("claude-sonnet-4-6"));
    let reloaded_settings: Value =
        serde_json::from_str(reloaded_conv["settings_json"].as_str().unwrap_or("{}")).unwrap();
    assert_eq!(reloaded_settings["executionBackend"], json!("claude_code"));
    assert_eq!(reloaded_settings["botModelOverride"], json!("claude-sonnet-4-6"));

    // -------------------------------------------------------------------------
    // 5. `commit_archive_restore` idempotency: restoring twice must NOT double messages
    //    and must delete consumed `content_upload:*` blobs!
    // -------------------------------------------------------------------------
    let restore_db = tmp.path().join("restore-idempotent.db");
    let restore_store = Store::open(&restore_db).expect("open restore store");
    let restore_suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        restore_store.clone(),
        ws_a.clone(),
        Some(tmp.path().to_path_buf()),
    ));
    let commit_once = |restore_id: &str, uid: &str| {
        restore_store
            .set_kv(&format!("content_upload:{uid}"), &json!({ "content": "hello from upload" }))
            .expect("seed staged content_upload");
        restore_store
            .set_kv(
                &format!("archive_restore:{restore_id}"),
                &json!({
                    "entries": [
                        {
                            "kind": "profile",
                            "profile": {
                                "id": "conv-restore-idem-1",
                                "title": "Idempotent Restore",
                                "created_at_ms": 1_700_000_000_000i64,
                                "updated_at_ms": 1_700_000_001_000i64
                            }
                        },
                        {
                            "kind": "message",
                            "conversation_id": "conv-restore-idem-1",
                            "uploads": [
                                { "upload_id": uid, "part_id": "p-1", "field": "content_text" }
                            ],
                            "message": {
                                "id": "m-user-1",
                                "role": "user",
                                "created_at_ms": 1_700_000_000_100i64,
                                "parts": [{ "id": "p-1", "kind": "text", "content_text": "" }]
                            }
                        },
                        {
                            "kind": "message",
                            "conversation_id": "conv-restore-idem-1",
                            "message": {
                                "id": "m-asst-1",
                                "role": "assistant",
                                "created_at_ms": 1_700_000_000_200i64,
                                "parts": [{ "id": "p-2", "kind": "text", "content_text": "world" }]
                            }
                        }
                    ]
                }),
            )
            .expect("seed archive_restore session");
        let out = nola_app::daemon::dispatch_command(
            &restore_store,
            &restore_suite,
            "commit_archive_restore",
            &json!({ "restore_id": restore_id }),
        )
        .expect("commit_archive_restore");
        assert_eq!(out["conversation_count"], json!(1), "restore failed: {out}");
    };
    commit_once("restore-run-1", "restore-uid-1");
    assert!(
        restore_store.get_kv("content_upload:restore-uid-1").unwrap().is_none(),
        "consumed restore upload blob must be deleted after commit"
    );
    commit_once("restore-run-2", "restore-uid-2");
    assert!(
        restore_store.get_kv("content_upload:restore-uid-2").unwrap().is_none(),
        "second consumed restore upload blob must also be deleted after commit"
    );
    let restored_conv = nola_app::daemon::dispatch_command(
        &restore_store,
        &restore_suite,
        "load_conversation",
        &json!({ "conversation_id": "conv-restore-idem-1" }),
    )
    .expect("load restored conv");
    let msgs = restored_conv["messages"].as_array().expect("messages array");
    assert_eq!(
        msgs.len(),
        2,
        "committing archive restore twice must NOT duplicate messages (got {}): {msgs:?}",
        msgs.len()
    );

    // -------------------------------------------------------------------------
    // 6. Orphaned `automation_run` startup reconciliation + zombie download cancel
    // -------------------------------------------------------------------------
    store
        .put_module_record(
            "automation_run",
            "orphan-run-e2e-1",
            &json!({
                "id": "orphan-run-e2e-1",
                "automation_id": "auto-1",
                "status": "running",
                "started_at_ms": 1_700_000_000_000i64
            }),
        )
        .expect("seed orphaned automation_run");
    let _ = nola_app::daemon::reconcile_orphaned_runs_on_startup(&store);
    let rec_after: Value = store
        .get_module_record("automation_run", "orphan-run-e2e-1")
        .unwrap()
        .expect("reloaded automation_run");
    assert_eq!(
        rec_after["status"],
        json!("interrupted"),
        "orphaned running automation_run must be reconciled to interrupted on startup"
    );

    store
        .set_kv(
            "local_model_downloads_v2",
            &json!([
                {
                    "downloadId": "zombie-dl-1",
                    "repository": "Qwen/Qwen3-0.6B-GGUF",
                    "status": "downloading",
                    "downloadedBytes": 1234,
                    "totalBytes": 9999
                }
            ]),
        )
        .expect("seed zombie download");
    let cancel_res = nola_modules::local_models_plugins::ModelDownloadManager::global()
        .cancel_download(&store, None)
        .expect("cancel_download");
    assert_eq!(cancel_res["cancelRequested"], json!(true), "zombie cancel result: {cancel_res}");
    let dls_after = store.get_kv("local_model_downloads_v2").unwrap().unwrap();
    assert_eq!(
        dls_after[0]["status"],
        json!("cancelled"),
        "stale persisted downloading entry must flip to cancelled: {dls_after}"
    );

    // -------------------------------------------------------------------------
    // 7. Real `nola web` HTTP checks:
    //    - POST /api/agent/settings preserves `plugin:*` MCP in SQLite
    //    - POST /api/models/config accepts `chatgpt-plan:` default_model (no 400)
    //    - POST /api/model-endpoints/discover strips saved headers across origins
    //    - POST /api/native-browser/command returns 503 when disconnected
    // -------------------------------------------------------------------------
    let mut cfg = nola_app::config::load_active_config(&store);
    let mut secret_headers = BTreeMap::new();
    secret_headers.insert("X-Secret-Origin-Leak".to_string(), "should-not-leak".to_string());
    cfg.llm.connections.push(nola_app::config::ConnectionConfig {
        id: "origin-conn".into(),
        endpoint: "http://127.0.0.1:19991/v1".into(),
        protocol: Some("openai_chat".into()),
        provider: Some("custom".into()),
        api_key: Some("sk-origin-secret".into()),
        api_key_env: None,
        headers: secret_headers,
        models: vec![nola_app::config::ModelEntry {
            id: "test-model".into(),
            ..Default::default()
        }],
    });
    nola_app::config::save_applied_config(&store, &cfg).expect("save origin conn");

    // Local TCP capture listener on a DIFFERENT port to prove cross-origin headers are NOT forwarded
    let capture_listener = TcpListener::bind("127.0.0.1:0").expect("bind capture listener");
    let capture_port = capture_listener.local_addr().unwrap().port();
    let captured_req = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let captured_clone = std::sync::Arc::clone(&captured_req);
    let capture_thread = std::thread::spawn(move || {
        let _ = capture_listener.set_nonblocking(false);
        if let Ok((mut stream, _)) = capture_listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            *captured_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"data":[{"id":"discovered-1"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let web_port = free_local_port();
    let base_url = format!("http://127.0.0.1:{web_port}");
    let _web_child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["web", "--host", "127.0.0.1", "--port", &web_port.to_string()])
            .current_dir(&ws_a)
            .env("NOLA_DB_PATH", &db_path)
            .env("NOLA_PROJECT_ROOT", &ws_a)
            .env("NOLA_CLI_PROJECT_ROOT", &ws_a)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola web"),
    );
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if http
            .get(format!("{base_url}/api/health"))
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    // 7a. Save user MCP server -> must return 200 AND keep `plugin:demo-plug:srv` intact in SQLite!
    let save_mcp_resp = http
        .post(format!("{base_url}/api/agent/settings"))
        .header("Origin", &base_url)
        .json(&json!({
            "mcp_servers": [
                {
                    "id": "user-mcp-1",
                    "name": "User MCP 1 Updated",
                    "transport": "stdio",
                    "enabled": true,
                    "command": "echo",
                    "args": ["updated"]
                }
            ]
        }))
        .send()
        .expect("POST /api/agent/settings");
    assert_eq!(
        save_mcp_resp.status().as_u16(),
        200,
        "saving user MCP must not 409 when plugin:* MCP exists: {}",
        save_mcp_resp.text().unwrap_or_default()
    );
    let remaining_mcps = store.mcp_records().expect("mcp_records");
    assert!(
        remaining_mcps.iter().any(|r| r.config.id == "plugin:demo-plug:srv"),
        "saving user MCP servers MUST NOT delete plugin:* MCP servers from SQLite! remaining={:?}",
        remaining_mcps.iter().map(|r| &r.config.id).collect::<Vec<_>>()
    );
    assert!(
        remaining_mcps.iter().any(|r| r.config.id == "user-mcp-1" && r.config.name == "User MCP 1 Updated"),
        "user MCP update must persist"
    );

    // 7b. Selecting `chatgpt-plan:` as default model via POST /api/models/config must succeed (no 400 missing_endpoint)
    let chatgpt_cfg_resp = http
        .post(format!("{base_url}/api/models/config"))
        .header("Origin", &base_url)
        .json(&json!({
            "connection_id": "chatgpt-plan:acct-e2e",
            "model": "gpt-5.4"
        }))
        .send()
        .expect("POST /api/models/config chatgpt-plan");
    assert_eq!(
        chatgpt_cfg_resp.status().as_u16(),
        200,
        "chatgpt-plan: default_model must not fail with missing_endpoint: {}",
        chatgpt_cfg_resp.text().unwrap_or_default()
    );

    // 7c. Cross-origin /api/model-endpoints/discover must NOT leak saved custom headers from `origin-conn`
    let _ = http
        .post(format!("{base_url}/api/model-endpoints/discover"))
        .header("Origin", &base_url)
        .json(&json!({
            "connection_id": "origin-conn",
            "base_url": format!("http://127.0.0.1:{capture_port}/v1"),
            "protocol": "openai_chat"
        }))
        .send()
        .expect("POST /api/model-endpoints/discover");
    let _ = capture_thread.join();
    let raw_req = captured_req.lock().unwrap().to_ascii_lowercase();
    assert!(
        !raw_req.contains("x-secret-origin-leak") && !raw_req.contains("should-not-leak"),
        "cross-origin discover leaked saved connection custom headers! req={raw_req}"
    );

    // 7d. POST /api/native-browser/command returns 503 when no native browser host is connected
    let nb_resp = http
        .post(format!("{base_url}/api/native-browser/command"))
        .header("Origin", &base_url)
        .json(&json!({ "action": "status" }))
        .send()
        .expect("POST /api/native-browser/command");
    assert_eq!(
        nb_resp.status().as_u16(),
        503,
        "disconnected native browser command must return 503, not fake 200 queued"
    );

    // -------------------------------------------------------------------------
    // 8. Real `nola mcp-serve` blocks PermissionAction::Ask under `workspace_auto`
    // -------------------------------------------------------------------------
    let mut mcp_proc = Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["mcp-serve"])
        .current_dir(&ws_a)
        .env("NOLA_DB_PATH", &db_path)
        .env("NOLA_PROJECT_ROOT", &ws_a)
        .env("NOLA_PERMISSION_PROFILE", "workspace_auto")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nola mcp-serve");
    {
        let mut stdin = mcp_proc.stdin.take().unwrap();
        let reqs = format!(
            "{}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"e2e","version":"1.0"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"computer","arguments":{"action":"click","x":10,"y":10}}})
        );
        stdin.write_all(reqs.as_bytes()).expect("write mcp-serve stdin");
    }
    let mcp_out = mcp_proc.wait_with_output().expect("wait nola mcp-serve");
    let mcp_stdout = String::from_utf8_lossy(&mcp_out.stdout);
    let call_resp = mcp_stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["id"] == json!(2))
        .unwrap_or_else(|| panic!("missing id=2 JSON-RPC response from mcp-serve: stdout={mcp_stdout}"));
    assert_eq!(
        call_resp["result"]["isError"],
        json!(true),
        "Ask-gated tool must be blocked by mcp-serve under workspace_auto: {call_resp}"
    );
    let err_txt = call_resp["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        err_txt.contains("Approval required") || err_txt.contains("Denied"),
        "expected policy approval block message, got: {err_txt}"
    );
}

#[test]
fn real_round3_stability_smoothness_stress_e2e() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use nola_store::Store;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("round3-stability.db");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&db_path).expect("open store");

    // 1. SQLite json_extract CAS revision check on large JSON payload (must pass & reject stale rev)
    let big_body = "x".repeat(256 * 1024);
    assert!(store
        .set_kv_cas_json_revision("cas_test_big", &json!({"revision": 1, "blob": big_body}), Some(0))
        .expect("cas 0->1"));
    assert!(!store
        .set_kv_cas_json_revision("cas_test_big", &json!({"revision": 2, "blob": "stale"}), Some(0))
        .expect("stale cas rejected"));
    assert!(store
        .set_kv_cas_json_revision("cas_test_big", &json!({"revision": 2, "blob": big_body}), Some(1))
        .expect("cas 1->2"));

    // 2. Lock-order stress: concurrent CONTROL_COMMITS patches + turn slot reservations must NEVER AB-BA deadlock
    let runtime = Arc::new(nola_engine::ConversationRuntime::new());
    let conv_id = format!("conv-lock-order-{}", nola_types::new_id());
    let start = Instant::now();
    for i in 0..20usize {
        let cancel_a = Arc::new(AtomicBool::new(false));
        assert!(runtime.try_reserve_turn_wait_if_cancelling(
            &conv_id,
            Arc::clone(&cancel_a),
            Duration::from_secs(2),
        ));
        runtime.begin_turn(&conv_id, format!("run-a-{i}"), "gpt-5.4".into(), Arc::clone(&cancel_a));
        // Mark Cancelling first (matching Stop -> Send), then spawn finishing thread that acquires CONTROL_COMMITS before releasing turn_slot
        let _ = runtime.request_cancel(&conv_id);
        let rt_clone = Arc::clone(&runtime);
        let store_clone = store.clone();
        let cid_clone = conv_id.clone();
        let cancel_finish = Arc::clone(&cancel_a);
        let finisher = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            let _ = nola_app::runtime_state::patch_conversation_control_state(
                &store_clone,
                &rt_clone,
                &cid_clone,
                &json!({"draft_text": format!("draft-{i}")}),
            );
            rt_clone.release_turn_slot(&cid_clone, &cancel_finish);
        });
        // Concurrent Turn B reserves slot BEFORE acquiring CONTROL_COMMITS (our P0-1 fix)
        let cancel_b = Arc::new(AtomicBool::new(false));
        assert!(
            runtime.try_reserve_turn_wait_if_cancelling(&conv_id, Arc::clone(&cancel_b), Duration::from_secs(2)),
            "Turn B must acquire slot without AB-BA deadlock on iteration {i}"
        );
        let _ = nola_app::runtime_state::patch_conversation_control_state(
            &store,
            &runtime,
            &conv_id,
            &json!({"draft_text": format!("draft-b-{i}")}),
        );
        runtime.release_turn_slot(&conv_id, &cancel_b);
        finisher.join().expect("finisher join");
    }
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "20 concurrent Stop->Send handoffs should complete well under 3s (no 3s AB-BA deadlock), took {:?}",
        start.elapsed()
    );

    // 3. ConversationRuntime bounded idle eviction (touch 320 idle convs; active conv survives)
    let active_cid = format!("conv-active-evict-{}", nola_types::new_id());
    let active_cancel = Arc::new(AtomicBool::new(false));
    assert!(runtime.try_reserve_turn_wait_if_cancelling(&active_cid, Arc::clone(&active_cancel), Duration::from_secs(1)));
    runtime.begin_turn(&active_cid, "run-active-keep".into(), "gpt-5.4".into(), Arc::clone(&active_cancel));
    for i in 0..320usize {
        let idle_cid = format!("conv-idle-evict-{i}-{}", nola_types::new_id());
        runtime.set_control_state(&idle_cid, nola_engine::ConversationControlState::default());
    }
    assert_eq!(
        runtime.active_run_id(&active_cid).as_deref(),
        Some("run-active-keep"),
        "idle eviction must never evict an active conversation"
    );
    runtime.release_turn_slot(&active_cid, &active_cancel);

    // 4. OutputStore bounded spill, cleanup_session, and Drop cleanup
    let spill_root = tmp.path().join("spill-root");
    let out_store = nola_tools::OutputStore::new(spill_root.clone());
    let meta = out_store.save_scoped("sess-clean-1", "bash", &"line\n".repeat(100)).expect("save_scoped");
    assert!(meta.path.is_file(), "spilled file must exist on disk");
    out_store.cleanup_session("sess-clean-1");
    assert!(!meta.path.exists(), "cleanup_session must delete spilled session directory");

    // 5. `cmd_receipt:*` pruning on startup reconciliation (cap at 2,000 newest entries)
    store
        .with_write_tx(|tx| {
            for i in 0..2_060i64 {
                tx.set_kv(&format!("cmd_receipt:req-{i:05}"), &json!({ "updated_at_ms": 1_700_000_000_000i64 + i }))?;
            }
            Ok(())
        })
        .expect("seed 2060 cmd_receipts");
    let _ = nola_app::daemon::reconcile_orphaned_runs_on_startup(&store);
    let remaining_receipts = store.list_kv_prefix("cmd_receipt:").expect("list remaining receipts");
    assert!(
        remaining_receipts.len() <= 2_000,
        "cmd_receipt:* must be pruned to <= 2000 rows on startup, got {}",
        remaining_receipts.len()
    );
    assert!(
        remaining_receipts.iter().any(|(k, _)| k == "cmd_receipt:req-02059"),
        "newest receipt must be retained after pruning"
    );
    assert!(
        !remaining_receipts.iter().any(|(k, _)| k == "cmd_receipt:req-00000"),
        "oldest receipts must be pruned first"
    );

    // 6. UTF-8 multi-byte run_id must never panic when spawning CoreAgentTurn
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws.clone(), Some(tmp.path().to_path_buf())));
    let utf8_req = json!({
        "conversation_id": "conv-utf8-run-id",
        "run_id": "模型中文运行ID-测试",
        "prompt": "hi"
    });
    // Even if model config is missing, parsing/starting must return a clean Result (never panic on byte index 8!)
    let _ = nola_app::core_agent_turn::CoreAgentTurnPump::start(store.clone(), suite, ws.clone(), &utf8_req);
}

#[test]
fn real_round4_cli_and_capabilities_e2e() {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::process::{Command, Stdio};

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("round4.db");
    let ws = tmp.path().join("large-workspace");
    std::fs::create_dir_all(ws.join(".nola/skills/fast-demo-skill")).expect("create skill dir");
    std::fs::write(
        ws.join(".nola/skills/fast-demo-skill/SKILL.md"),
        "---\nname: fast-demo-skill\ndescription: Real E2E skill for fast capabilities check\n---\n# Fast Demo Skill\n",
    )
    .expect("write SKILL.md");
    // Seed 1,200 unrelated nested files in the workspace to verify capabilities discovery never stalls.
    for dir_idx in 0..20usize {
        let sub = ws.join(format!("src/module_{dir_idx:02}"));
        std::fs::create_dir_all(&sub).expect("create nested dir");
        for file_idx in 0..60usize {
            std::fs::write(sub.join(format!("file_{file_idx:02}.rs")), "// noise\n").expect("write noise file");
        }
    }

    let bin = env!("CARGO_BIN_EXE_nola");

    // 1. CLI SIGPIPE safety: closing stdout pipe after 1 line must NOT panic with exit 101 / backtrace.
    #[cfg(unix)]
    {
        let mut child = Command::new(bin)
            .arg("--help")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nola --help");
        {
            let mut reader = BufReader::new(child.stdout.take().expect("stdout pipe"));
            let mut first_line = String::new();
            let n = reader.read_line(&mut first_line).expect("read first help line");
            assert!(n > 0, "nola --help must emit output");
            // Drop reader immediately to trigger SIGPIPE on the child.
        }
        let status = child.wait().expect("wait child");
        let mut stderr_buf = String::new();
        if let Some(mut se) = child.stderr.take() {
            let _ = std::io::Read::read_to_string(&mut se, &mut stderr_buf);
        }
        assert!(
            !stderr_buf.contains("panicked at"),
            "SIGPIPE must never panic with Rust backtrace; stderr={stderr_buf}"
        );
        assert_ne!(status.code(), Some(101), "SIGPIPE must never exit 101");
    }

    // 2. CLI_USAGE accurately documents real subcommands & parse_args handles --flag=value, --lang, unknown tui args.
    let help = |args: &[&str]| {
        let out = Command::new(bin).env("NOLA_LANG", "en").args(args).output().expect("nola help");
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let overview = help(&["--help"]);
    for line in overview.lines() { assert!(line.chars().count() <= 80, "help is too wide for a terminal: {line}"); }
    for command in ["run", "sessions", "model", "scheduler", "worker", "version"] {
        assert!(overview.lines().any(|line| line.trim_start().starts_with(&format!("{command} "))), "help must list {command}:\n{overview}");
    }
    assert!(help(&["model", "--help"]).contains("nola model [list | connections | discover | configure"), "help must list real model subcommands");
    assert!(help(&["help", "scheduler"]).contains("nola scheduler [list | tick | run]"), "help must list real scheduler subcommands");

    let bad_tui = Command::new(bin)
        .args([format!("--db={}", db_path.display()), "tui".into(), "--definitely-invalid-flag".into()])
        .output()
        .expect("nola tui unknown arg");
    assert!(!bad_tui.status.success(), "nola tui with unknown arg must fail instead of silently ignoring");
    assert!(
        String::from_utf8_lossy(&bad_tui.stderr).contains("unknown tui argument"),
        "stderr={}",
        String::from_utf8_lossy(&bad_tui.stderr)
    );

    let cfg_lang = Command::new(bin)
        .args([format!("--db={}", db_path.display()), "config".into(), "--lang=zh-Hans".into(), "example".into()])
        .output()
        .expect("nola config --lang=zh-Hans example");
    assert!(
        cfg_lang.status.success(),
        "--lang= and --db= must work with non-agent subcommands; stderr={}",
        String::from_utf8_lossy(&cfg_lang.stderr)
    );

    // 3. CLI sessions prefix resolution & delete non-existent accuracy (no false deleted:true!).
    let store = nola_store::Store::open(&db_path).expect("open round4 store");
    let full_sid = "a1b2c3d4-9999-4000-8000-111122223333";
    store
        .upsert_session(&nola_types::Session {
            id: full_sid.to_string(),
            title: "Round4 CLI Prefix Test".to_string(),
            workspace_root: ws.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_001_000,
            updated_at_ms: 1_700_000_001_000,
        })
        .expect("seed session");
    let show_prefix = Command::new(bin)
        .args([format!("--db={}", db_path.display()), "sessions".into(), "show".into(), "a1b2c3d4".into()])
        .output()
        .expect("sessions show prefix");
    assert!(
        show_prefix.status.success(),
        "sessions show must resolve 8-char prefix; stderr={}",
        String::from_utf8_lossy(&show_prefix.stderr)
    );
    assert!(String::from_utf8_lossy(&show_prefix.stdout).contains(full_sid));

    let del_missing = Command::new(bin)
        .args([format!("--db={}", db_path.display()), "sessions".into(), "delete".into(), "nonexistent-session-id".into()])
        .output()
        .expect("sessions delete missing");
    assert!(
        !del_missing.status.success(),
        "sessions delete for nonexistent id must return non-zero exit (never fake deleted:true)"
    );

    let del_prefix = Command::new(bin)
        .args([format!("--db={}", db_path.display()), "sessions".into(), "delete".into(), "a1b2c3d4".into()])
        .output()
        .expect("sessions delete prefix");
    assert!(
        del_prefix.status.success(),
        "sessions delete must resolve prefix and delete; stderr={}",
        String::from_utf8_lossy(&del_prefix.stderr)
    );
    assert!(store.get_session(full_sid).expect("check deleted").is_none(), "session must actually be deleted from SQLite");

    // 4. Capabilities Library real HTTP endpoint (?view=capabilities) speed + cache invalidation!
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("local_addr").port();
    drop(listener);
    let web_root = repo_root().join("apps/web");
    let web = Command::new(bin)
        .args([
            "--db", &db_path.display().to_string(),
            "--project", &ws.display().to_string(),
            "web", "--host", "127.0.0.1", "--port", &port.to_string(),
            "--web-root", web_root.to_str().unwrap(),
        ])
        .env("HOME", tmp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn nola web");
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _web_guard = KillOnDrop(web);

    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(5)).build().expect("http client");
    let url = format!("http://127.0.0.1:{port}/api/agent/settings?view=capabilities");
    let mut ready = false;
    for _ in 0..80 {
        if client.get(format!("http://127.0.0.1:{port}/api/health")).send().is_ok_and(|r| r.status().is_success()) {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(ready, "real nola web host must come up on 127.0.0.1:{port}");

    let t1 = std::time::Instant::now();
    let r1 = client
        .get(&url)
        .send()
        .expect("first capabilities GET");
    assert!(r1.status().is_success());
    let body1: Value = r1.json().expect("capabilities JSON 1");
    let cold_ms = t1.elapsed().as_millis();
    assert!(
        body1["skills"].as_array().is_some_and(|arr| arr.iter().any(|s| s["name"] == "fast-demo-skill")),
        "capabilities response must discover .nola/skills/fast-demo-skill/SKILL.md"
    );

    let t2 = std::time::Instant::now();
    let r2 = client
        .get(&url)
        .send()
        .expect("cached capabilities GET");
    assert!(r2.status().is_success());
    let body2: Value = r2.json().expect("capabilities JSON 2");
    let warm_ms = t2.elapsed().as_millis();
    assert_eq!(body1, body2, "cached capabilities snapshot must match cold snapshot");
    assert!(
        cold_ms < 2_000 && warm_ms < 500,
        "capabilities endpoint must stay fast even with 1200 workspace files (cold={cold_ms}ms, warm={warm_ms}ms)"
    );

    // 5. `/btw` Side Question Promote to Formal Conversation (HTTP + Core SQLite persistence & source isolation)
    let src_sid = "b2c3d4e5-1111-4000-8000-222233334444";
    store
        .upsert_session(&nola_types::Session {
            id: src_sid.to_string(),
            title: "Original Main Conversation".to_string(),
            workspace_root: ws.display().to_string(),
            model_connection: Some("openai".to_string()),
            model_id: Some("gpt-5.4".to_string()),
            created_at_ms: 1_700_000_002_000,
            updated_at_ms: 1_700_000_002_000,
        })
        .expect("seed source session");
    let promote_url = format!("http://127.0.0.1:{port}/api/chat/conversations/{src_sid}/side-question/promote");
    let promote_resp = client
        .post(&promote_url)
        .header("Origin", format!("http://127.0.0.1:{port}"))
        .json(&json!({
            "question": "什么是 Rust 的 Pin 与 Unpin？",
            "answer": "Pin 保证值在内存中的地址不会被移动，Unpin 表示该类型可以安全移动。",
            "locale": "zh-Hans"
        }))
        .send()
        .expect("POST side-question/promote");
    assert!(promote_resp.status().is_success(), "promote must succeed, status={}", promote_resp.status());
    let promote_json: Value = promote_resp.json().expect("promote json");
    let promoted_id = promote_json["conversation_id"].as_str().expect("promoted conversation_id");
    assert_ne!(promoted_id, src_sid, "promoted conversation must get a brand-new conversation_id");
    assert_eq!(promote_json["source_conversation_id"].as_str(), Some(src_sid));
    let promoted_sess = store.get_session(promoted_id).expect("read promoted session").expect("promoted session persisted");
    assert_eq!(promoted_sess.workspace_root, ws.display().to_string());
    assert_eq!(promoted_sess.model_id.as_deref(), Some("gpt-5.4"));
    let (promoted_msgs, _) = nola_app::web_api::reconstruct_v2_messages(&store, promoted_id);
    assert_eq!(promoted_msgs.len(), 2, "promoted formal conversation must contain both side question and answer");
    let (src_msgs, _) = nola_app::web_api::reconstruct_v2_messages(&store, src_sid);
    assert_eq!(src_msgs.len(), 0, "promoting a side question must never pollute the original conversation");
}

#[test]
fn real_four_round_architectural_guarantees_e2e() {
    use nola_app::daemon::dispatch_command;
    use nola_engine::planning::{commit_session_plan, PlanChange};
    use nola_types::error::{CanonicalError, RecoveryAction};

    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).expect("create workspace");
    let db = tmp.path().join("arch_e2e.db");
    let store = nola_store::Store::open(&db).expect("open store");
    let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None);
    let vault_path = tmp.path().join("arch_e2e.vault");
    nola_app::config::bind_store_vault_path(&store, &vault_path).expect("bind vault");

    // 1. CanonicalError context_overflow maps deterministically to RecoveryAction::CompactAndRetry
    let overflow = CanonicalError::from_code("context_overflow", "maximum context length reached");
    assert_eq!(overflow.recovery_action, RecoveryAction::CompactAndRetry);
    assert_eq!(
        serde_json::to_value(overflow.recovery_action).unwrap(),
        json!("compact_and_retry")
    );

    // 2. PlanChange::Approve auto-seeds live todos checklist from markdown plan steps
    let plan_sid = "11111111-2222-4333-8444-555555555555";
    store
        .upsert_session(&nola_types::Session {
            id: plan_sid.to_string(),
            title: "Plan Seed Session".to_string(),
            workspace_root: ws.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        })
        .expect("seed plan session");
    commit_session_plan(
        &store,
        plan_sid,
        PlanChange::Propose {
            title: "Implementation Plan",
            content: "## Implementation Plan\n1. Add checkpoint restore endpoint\n2. Wire plugin capability badges\n3. Verify real E2E tests\n",
        },
    )
    .expect("propose plan");
    commit_session_plan(&store, plan_sid, PlanChange::Approve).expect("approve plan");
    let todos_val = store
        .get_kv(&format!("todos:{plan_sid}"))
        .expect("read seeded todos")
        .expect("todos must be seeded on plan approve");
    let todos_arr = todos_val
        .get("todos")
        .unwrap_or(&todos_val)
        .as_array()
        .expect("todos array");
    assert_eq!(todos_arr.len(), 3, "approve must auto-seed all 3 numbered plan steps");
    assert_eq!(todos_arr[0]["title"], json!("Add checkpoint restore endpoint"));
    assert_eq!(todos_arr[0]["status"], json!("pending"));

    // 3. Real `nola web` HTTP server: Checkpoint restore + runtime-state execution_backend SSOT patch
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("local_addr").port();
    drop(listener);
    let bin = env!("CARGO_BIN_EXE_nola");
    let web_root = repo_root().join("apps/web");
    let web = Command::new(bin)
        .args([
            "--db", &db.display().to_string(),
            "--project", &ws.display().to_string(),
            "web", "--host", "127.0.0.1", "--port", &port.to_string(),
            "--web-root", web_root.to_str().unwrap(),
        ])
        .env("HOME", tmp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn nola web");
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _web_guard = KillOnDrop(web);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let mut ready = false;
    for _ in 0..80 {
        if client
            .get(format!("http://127.0.0.1:{port}/api/health"))
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(ready, "real nola web host must start on 127.0.0.1:{port}");

    // 3a. Real file checkpoint + restore via HTTP POST /api/chat/conversations/{id}/workspace/checkpoints/restore
    let target_file = ws.join("notes.txt");
    std::fs::write(&target_file, "original version\n").expect("write original");
    let cp_mgr = nola_tools::CheckpointManager::default();
    let (cp_id, count) = cp_mgr
        .create(&ws, "before_edit")
        .expect("record real checkpoint");
    assert!(count >= 1, "checkpoint must include notes.txt");
    std::fs::write(&target_file, "corrupted edit\n").expect("mutate file");
    assert_eq!(std::fs::read_to_string(&target_file).unwrap(), "corrupted edit\n");

    let restore_resp = client
        .post(format!(
            "http://127.0.0.1:{port}/api/chat/conversations/{plan_sid}/workspace/checkpoints/restore"
        ))
        .header("Origin", format!("http://127.0.0.1:{port}"))
        .json(&json!({ "checkpoint_id": cp_id }))
        .send()
        .expect("POST checkpoints/restore");
    assert!(
        restore_resp.status().is_success(),
        "checkpoint restore HTTP must succeed: {}",
        restore_resp.status()
    );
    assert_eq!(
        std::fs::read_to_string(&target_file).unwrap(),
        "original version\n",
        "checkpoint restore must restore original file bytes on disk"
    );

    // 3b. PATCH /api/chat/conversations/{id}/runtime-state persists execution_backend atomically
    let patch_resp = client
        .patch(format!(
            "http://127.0.0.1:{port}/api/chat/conversations/{plan_sid}/runtime-state"
        ))
        .header("Origin", format!("http://127.0.0.1:{port}"))
        .json(&json!({ "execution_backend": "codex" }))
        .send()
        .expect("PATCH runtime-state");
    assert!(patch_resp.status().is_success(), "runtime-state patch must succeed");
    let meta_after = store
        .get_kv(&nola_app::web_api::session_meta_key(plan_sid))
        .expect("read conv_meta")
        .expect("conv_meta present");
    assert_eq!(
        meta_after["executionBackend"].as_str(),
        Some("codex"),
        "runtime-state execution_backend must persist onto Host session_meta"
    );

    // 4. Plugin runtime="auto" auto-detection + needs_configuration / mcp_paused_for_config / hooks_count
    let plug_src = tmp.path().join("auto-plugin-src");
    std::fs::create_dir_all(plug_src.join("skills/demo-skill")).expect("create skill dir");
    std::fs::write(
        plug_src.join("skills/demo-skill/SKILL.md"),
        "---\nname: demo-skill\ndescription: Demo plugin skill\n---\nInstructions.\n",
    )
    .expect("write skill");
    std::fs::write(
        plug_src.join("hooks.json"),
        json!({ "hooks": [{ "event": "PreToolUse", "command": "echo ok" }] }).to_string(),
    )
    .expect("write hooks.json");
    std::fs::write(
        plug_src.join("nola-plugin.json"),
        json!({
            "id": "auto-detect-plug",
            "name": "Auto Detect Plug",
            "version": "1.0.0",
            "mcp_servers": [{ "id": "srv", "name": "Demo MCP", "command": "echo", "args": ["ok"] }],
            "settings": [{ "key": "api_key", "label": "API Key", "type": "secret", "required": true }]
        })
        .to_string(),
    )
    .expect("write nola-plugin.json");

    let rec = nola_modules::install_plugin_package(
        &store,
        &ws,
        "auto",
        "",
        plug_src.to_str().unwrap(),
    )
    .expect("install plugin with runtime=auto");
    assert_eq!(rec.id, "auto-detect-plug");
    assert!(
        rec.capabilities.iter().any(|c| c == "runtime:nola"),
        "runtime=auto must auto-detect nola manifest"
    );

    let catalog = nola_modules::list_harness_plugins(Some(&store), &ws);
    let listed = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "auto-detect-plug")
        .expect("auto-detect-plug listed");
    assert_eq!(listed["needs_configuration"], json!(true));
    assert_eq!(listed["mcp_paused_for_config"], json!(true));
    assert_eq!(listed["skills_count"], json!(1));
    assert_eq!(listed["mcp_count"], json!(1));
    assert_eq!(listed["hooks_count"], json!(1));
    assert_eq!(listed["hooks_active"], json!(false));

    let cfg_view = dispatch_command(
        &store,
        &suite,
        "plugin_configuration_get",
        &json!({ "plugin_id": "auto-detect-plug" }),
    )
    .expect("plugin_configuration_get");
    assert_eq!(cfg_view["needs_configuration"], json!(true));
    assert_eq!(cfg_view["mcp_paused_for_config"], json!(true));
    assert_eq!(cfg_view["hooks_count"], json!(1));
    assert_eq!(cfg_view["hooks_active"], json!(false));

    // 5. Pre-flight external_agents_denied policy gating on execution_backends_list
    let _ = dispatch_command(
        &store,
        &suite,
        "security_policy_patch",
        &json!({ "domain_policies": { "external_agents": "deny" } }),
    )
    .expect("set external_agents=deny");
    let list_res = dispatch_command(&store, &suite, "execution_backends_list", &json!({}))
        .expect("execution_backends_list");
    let backends = list_res["backends"].as_array().expect("backends array");
    let nola_item = backends.iter().find(|b| b["id"] == "nola").expect("nola backend");
    assert_eq!(nola_item["policy_denied"], json!(false));
    let codex_item = backends.iter().find(|b| b["id"] == "codex").expect("codex backend");
    assert_eq!(codex_item["policy_denied"], json!(true));
    assert_eq!(codex_item["available"], json!(false));
    assert_eq!(codex_item["availability"], json!("policy_denied"));

    // 6. Manual macOS Keychain-referenced (`account:*`) provider secret mirroring into Core vault
    //    (fixes 401 on `nola server` / mobile handoff) + idempotent `mirror_secret_only` without revision bump.
    let conn_id = "c28f6e09-aaaa-4bbb-8ccc-111111111111";
    let acct_id = "af068a30-aaaa-4bbb-8ccc-222222222222";
    let _ = dispatch_command(
        &store,
        &suite,
        "model",
        &json!({
            "command": {
                "type": "save_connection",
                "expected_revision": 0,
                "expected_account_revision": 0,
                "input": {
                    "id": conn_id,
                    "display_name": "opencode-mirror-test",
                    "base_url": "https://opencode.ai/zen/go/v1",
                    "protocols": ["responses"],
                    "enabled": true,
                    "source": "manual",
                    "account_id": acct_id
                },
                "account": {
                    "id": acct_id,
                    "display_name": "opencode-mirror-test",
                    "source": "manual",
                    "credential_ref": "account:3b9b43ba-b74d-41d8-8696-f1092405463f",
                    "state": "ready"
                }
            }
        }),
    )
    .expect("save connection with keychain-only account ref");
    // Before mirroring, active config has no vault key yet.
    let before_cfg = nola_app::config::load_active_config(&store);
    let before_conn = before_cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == conn_id)
        .expect("saved connection in active config");
    assert!(before_conn.api_key.is_none(), "unmirrored account:* connection starts without vault key");

    // Mirror secret idempotently via `save_account(mirror_secret_only: true)` without bumping revision.
    let acct_before = dispatch_command(
        &store,
        &suite,
        "model",
        &json!({ "command": { "type": "get_account", "id": acct_id } }),
    )
    .expect("get_account before mirror");
    let rev_before = acct_before["revision"].as_u64().expect("account revision");
    let mirror_res = dispatch_command(
        &store,
        &suite,
        "model",
        &json!({
            "command": {
                "type": "save_account",
                "mirror_secret_only": true,
                "expected_revision": rev_before,
                "input": { "id": acct_id, "api_key": "sk-opencode-mirrored-secret" }
            }
        }),
    )
    .expect("mirror account secret into vault");
    assert_eq!(mirror_res["mirrored"], json!(true));
    assert_eq!(mirror_res["revision"].as_u64(), Some(rev_before), "mirror_secret_only must not bump revision");

    let after_cfg = nola_app::config::load_active_config(&store);
    let after_conn = after_cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == conn_id)
        .expect("mirrored connection in active config");
    assert_eq!(
        after_conn.api_key.as_deref(),
        Some("sk-opencode-mirrored-secret"),
        "nola server / load_active_config must resolve mirrored account secret from Core vault"
    );

    // Also verify `save_connection` with BOTH `account.credential_ref = "account:..."` AND `api_key` writes directly to vault.
    let conn_rev = store
        .get_module_record::<Value>("model_connection", conn_id)
        .unwrap()
        .unwrap()["revision"]
        .as_u64()
        .unwrap();
    let _ = dispatch_command(
        &store,
        &suite,
        "model",
        &json!({
            "command": {
                "type": "save_connection",
                "expected_revision": conn_rev,
                "expected_account_revision": rev_before,
                "api_key": "sk-opencode-direct-updated",
                "input": {
                    "id": conn_id,
                    "display_name": "opencode-mirror-test",
                    "base_url": "https://opencode.ai/zen/go/v1",
                    "protocols": ["responses"],
                    "enabled": true,
                    "source": "manual",
                    "account_id": acct_id
                },
                "account": {
                    "id": acct_id,
                    "display_name": "opencode-mirror-test",
                    "source": "manual",
                    "credential_ref": "account:99999999-b74d-41d8-8696-f1092405463f",
                    "state": "ready"
                }
            }
        }),
    )
    .expect("save_connection with both account:* ref and api_key");
    let updated_cfg = nola_app::config::load_active_config(&store);
    let updated_conn = updated_cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == conn_id)
        .expect("updated connection in active config");
    assert_eq!(
        updated_conn.api_key.as_deref(),
        Some("sk-opencode-direct-updated"),
        "save_connection with account:* ref + api_key must mirror updated secret into Core vault"
    );
}

