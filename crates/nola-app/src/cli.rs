// SPDX-License-Identifier: Apache-2.0
//! Unified CLI command router supporting headless JSON/text runs, macOS `nola run`,
//! Harbor evals, config validation/apply, redacted model management & probing,
//! MCP CRUD/OAuth, skills, harness plugins, sessions, GoalWorker, RoomRuntime,
//! AutomationScheduler, Software Updater, TUI, WebHost, and UDS daemon.

use std::collections::{BTreeMap, BTreeSet};
use crate::daemon::live_journal::format_tool_display_title;
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::{
    register_planning_tools, register_subagent_tools, AgentEngine, AgentEvent, AgentRunConfig,
    ApprovalCallback, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
    PlanningState, SubagentManager, UserInputCallback,
};
use nola_mcp::McpManager;
use nola_modules::a2ui::register_scoped_tools_with_turn as register_a2ui_tools;
use nola_modules::code_memory::codebase_architecture;
use nola_modules::local_models_plugins::{
    find_binary_on_path, install_plugin_package, active_desktop_plugin_pages, list_harness_plugins,
    probe_engine_status, probe_hardware, recommend_local_models, reconcile_enabled_plugins,
    run_engine_setup, search_hub_models, ModelDownloadManager, ModelDownloadPlan, KIND_LOCAL_MODEL,
    KIND_PLUGIN,
};
use nola_modules::skills::{
    discover_skills_detailed, prepare_github_skill_package, set_skill_enabled,
};
use nola_modules::updater::verify_signed_feed_bytes;
use nola_modules::{
    effective_mcp_servers,
    check_for_update, download_update_package, list_data_source_usage, AutomationScheduler,
    ExtendedGoalRecord, GoalWorker, ModulesSuite, RoomRuntime,
};
use nola_store::{Store, Vault, PROTOCOL_VERSION};
use nola_tools::{OutputStore, SandboxMode, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, GoalStatus, HostCapabilities, LocalModelRecord, McpServerConfig,
    McpTransport, ModelProtocol, ModelRouteConfig, PermissionProfile, PluginRecord,
};
use serde_json::{json, Value};

use crate::config::{
    apply_config_file, bind_store_vault_path, default_db_path, default_home_dir,
    default_vault_path, discover_config_path, frozen_system_blocks_for_run, load_active_config,
    parse_applied_config_json, read_config_file_safe, redacted_applied_llm_config,
    resolve_fallback_routes, resolve_model_route, save_applied_config, strip_jsonc, AppliedConfig,
    ConnectionConfig, DefaultModelSelection, ModelEntry,
};
use crate::tui::TuiLaunchOptions;

mod domain_cmds;
mod model_cmd;
mod model_import;
mod model_siwc;
mod plugin_cmd;
mod run_turn;

#[allow(unused_imports)]
pub(crate) use model_import::{extract_import_candidates_with_options, ExtractedImportCandidate};
use domain_cmds::*;
use model_cmd::*;
use model_import::*;
use model_siwc::*;
use plugin_cmd::*;
use run_turn::*;

const EXAMPLE_CONFIG_JSONC: &str = r#"{
  // Nola v2 configuration template (supports JSONC comments & trailing commas)
  "llm": {
    "default_model": {
      "connection": "openai",
      "model": "gpt-4.1",
    },
    "connections": [
      {
        "id": "openai",
        "endpoint": "https://api.openai.com/v1",
        "protocol": "responses",
        // Prefer api_key_env over inline secrets!
        "api_key_env": "OPENAI_API_KEY",
        "models": [
          {
            "id": "gpt-4.1",
            "context_window": 128000,
            "max_output_tokens": 16384,
            "temperature": 0.2,
          },
        ],
      },
    ],
  },
  "network_policy": "allow",
  "max_iterations": 0,
  "instructions": [],
}
"#;

#[derive(Debug, Default)]
struct CliOptions {
    project: Option<PathBuf>,
    db_path: Option<PathBuf>,
    json_mode: bool,
    json_schema: Option<String>,
    yes: bool,
    permission_profile: Option<PermissionProfile>,
    profile: Option<String>,
    network_policy: Option<String>,
    force_tool_set: ForceToolSet,
    session_id: Option<String>,
    resume: bool,
    continue_last: bool,
    max_steps: Option<usize>,
    prompt: Option<String>,
    model: Option<String>,
    endpoint: Option<String>,
    reasoning_effort: Option<String>,
    no_tools: bool,
    output_file: Option<PathBuf>,
    debug: bool,
    lang: Option<String>,
    host_request_stdin: bool,
    allowed_dirs: Vec<PathBuf>,
    skill_dirs: Vec<PathBuf>,
    no_skills: bool,
    github_skills: Vec<String>,
    double_dash_pos: Option<usize>,
    positional: Vec<String>,
}

pub fn run_from_env() -> Result<u8, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_with_args(&args)
}

fn is_known_subcommand(cmd: &str) -> bool {
    matches!(
        cmd,
        "help"
            | "version"
            | "init"
            | "config"
            | "model"
            | "model-import-bridge"
            | "model-siwc-bridge"
            | "mcp"
            | "skills"
            | "skill"
            | "memory"
            | "sessions"
            | "session"
            | "plugin"
            | "plugins"
            | "modules"
            | "goal"
            | "room"
            | "scheduler"
            | "update"
            | "wiki"
            | "run"
            | "web"
            | "server"
            | "daemon"
            | "tui"
            | "resume"
            | "ask"
            | "chat"
    )
}

fn subcommand_wants_help(cmd: &str, rest: &[String], double_dash_pos: Option<usize>) -> bool {
    let limit = double_dash_pos
        .map(|pos| pos.saturating_sub(1))
        .unwrap_or(rest.len());
    let scan = &rest[..limit.min(rest.len())];
    if matches!(scan.first().map(String::as_str), Some("--help" | "-h")) {
        return true;
    }
    if cmd == "run" {
        return false;
    }
    let mut skip_next = false;
    for a in scan {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            a.as_str(),
            "--arg"
                | "--command"
                | "--name"
                | "--url"
                | "--id"
                | "--version"
                | "--entry"
                | "--capability"
                | "--to"
                | "--sha256"
                | "--socket"
                | "--parent-pid"
                | "--host"
                | "--port"
                | "--web-root"
                | "--assets"
                | "--transport"
                | "--env"
                | "--source"
                | "--feed"
                | "--target"
                | "--objective"
                | "--criteria"
                | "--note"
                | "--endpoint"
                | "--model"
                | "--model-name"
                | "--protocol"
                | "--provider"
                | "--api-key"
                | "--api-key-env"
                | "--credential-ref"
                | "--path"
                | "--operation"
                | "--op"
                | "--plan-id"
                | "--timeout"
                | "--output"
                | "-o"
        ) {
            skip_next = true;
            continue;
        }
        if a == "--help" || a == "-h" {
            return true;
        }
    }
    false
}

fn list_execution_backends_json() -> Value {
    let ver = env!("CARGO_PKG_VERSION");
    let mut backends = vec![json!({
        "id": "nola",
        "display_name": "Nola",
        "availability": "available",
        "available": true,
        "version": ver,
        "diagnostic": Value::Null,
        "models": [],
        "default_model_id": Value::Null,
        "capabilities": {
            "supports_permission_bridge": true
        }
    })];
    for (id, display_name, bin) in [
        ("codex", "Codex", "codex"),
        ("claude_code", "Claude Code", "claude"),
        ("opencode", "OpenCode", "opencode"),
    ] {
        let found = find_binary_on_path(bin);
        let available = found.is_some();
        let diagnostic = if available {
            Value::Null
        } else {
            json!(format!("{bin} binary not found on PATH"))
        };
        let (models, default_model_id) = if available && id == "codex" {
            (
                json!([
                    {
                        "id": "gpt-5.4",
                        "display_name": "GPT-5.4",
                        "is_default": true,
                        "supports_reasoning": true
                    },
                    {
                        "id": "gpt-5.3-codex",
                        "display_name": "GPT-5.3 Codex",
                        "is_default": false,
                        "supports_reasoning": true
                    }
                ]),
                json!("gpt-5.4"),
            )
        } else {
            (json!([]), Value::Null)
        };
        backends.push(json!({
            "id": id,
            "display_name": display_name,
            "availability": if available { "available" } else { "unavailable" },
            "available": available,
            "version": Value::Null,
            "diagnostic": diagnostic,
            "models": models,
            "default_model_id": default_model_id,
            "capabilities": {
                "supports_permission_bridge": false
            }
        }));
    }
    Value::Array(backends)
}

pub fn run_with_args(args: &[String]) -> Result<u8, String> {
    if let Some(result) = crate::web_server::tailcat_client::run_if_requested(args) { return result.map(|_| 0); }
    let opts = parse_args(args)?;

    // Dispatch metadata and DB-free commands BEFORE opening SQLite (avoid side-effect DB creation).
    if let Some(cmd) = opts.positional.first().map(String::as_str) {
        let rest = &opts.positional[1..];
        if opts.double_dash_pos.is_none() {
            if let Some(result) = crate::web_server::tailcat_client::run_if_requested(&opts.positional) { return result.map(|_| 0); }
        }
        if opts.double_dash_pos != Some(0)
            && is_known_subcommand(cmd)
            && subcommand_wants_help(cmd, rest, opts.double_dash_pos)
        {
            print_command_help(cmd);
            return Ok(0);
        }
        match cmd {
            "help" | "--help" | "-h" => {
                print_help();
                return Ok(0);
            }
            "version" | "--version" | "-V" => {
                let ver = env!("CARGO_PKG_VERSION");
                if opts.json_mode {
                    println!(
                        "{}",
                        json!({
                            "name": "nola",
                            "version": ver,
                            "protocol_version": PROTOCOL_VERSION
                        })
                    );
                } else {
                    println!("nola {ver}");
                }
                return Ok(0);
            }
            "--list-execution-backends" => {
                println!("{}", list_execution_backends_json());
                return Ok(0);
            }
            "config" if rest.first().map(String::as_str) == Some("example") => {
                print!("{EXAMPLE_CONFIG_JSONC}");
                return Ok(0);
            }
            "update" => return handle_update_cmd(rest),
            _ => {}
        }
    }

    let workspace = opts
        .project
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let db_path = opts.db_path.clone().unwrap_or_else(default_db_path);
    let is_server_cmd = matches!(opts.positional.first().map(String::as_str), Some("server" | "daemon"));
    let archive_incompatible_dir: Option<PathBuf> = if is_server_cmd {
        let rest = &opts.positional[1..];
        let mut found_dir = None;
        let mut idx = 0;
        while idx < rest.len() {
            if rest[idx] == "--archive-incompatible-store" {
                if let Some(dir) = rest.get(idx + 1) {
                    found_dir = Some(PathBuf::from(dir));
                }
                idx += 2;
            } else if let Some(val) = rest[idx].strip_prefix("--archive-incompatible-store=") {
                found_dir = Some(PathBuf::from(val));
                idx += 1;
            } else {
                idx += 1;
            }
        }
        found_dir
    } else {
        None
    };
    let store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(first_err) => {
            let err_text = first_err.to_string();
            let is_incompatible = err_text.contains("unsupported database schema")
                || err_text.contains("user_version")
                || err_text.contains("incompatible")
                || err_text.contains("file is not a database");
            if is_server_cmd && is_incompatible {
                if let Some(archive_dir) = archive_incompatible_dir {
                    std::fs::create_dir_all(&archive_dir).map_err(|e| {
                        format!(
                            "failed to create archive directory '{}': {e}",
                            archive_dir.display()
                        )
                    })?;
                    let base_name = db_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("nola.db");
                    for suffix in ["", "-wal", "-shm"] {
                        let src = if suffix.is_empty() {
                            db_path.clone()
                        } else {
                            PathBuf::from(format!("{}{}", db_path.display(), suffix))
                        };
                        if src.exists() {
                            let dst = archive_dir.join(format!("{base_name}{suffix}"));
                            std::fs::rename(&src, &dst)
                                .or_else(|_| {
                                    std::fs::copy(&src, &dst)
                                        .and_then(|_| std::fs::remove_file(&src))
                                })
                                .map_err(|e| {
                                    format!(
                                        "failed to archive incompatible store '{}' to '{}': {e}",
                                        src.display(),
                                        dst.display()
                                    )
                                })?;
                        }
                    }
                    Store::open(&db_path)
                        .map_err(|e| format!("failed to open fresh store after archive: {e}"))?
                } else {
                    let failure = json!({
                        "type": "nola.service.startup_failure",
                        "protocol_version": 1,
                        "code": "incompatible_canonical_store",
                        "detail": err_text
                    });
                    eprintln!("{failure}");
                    return Ok(1);
                }
            } else {
                return Err(format!("failed to open store: {first_err}"));
            }
        }
    };
    bind_store_vault_path(&store, &default_vault_path(&db_path))?;
    let home = Some(default_home_dir());
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        workspace.clone(),
        home.clone(),
    ));

    if let Some(cmd) = opts.positional.first().map(String::as_str) {
        match cmd {
            "init" => return handle_init_cmd(&workspace, &opts.positional[1..]),
            "config" => return handle_config_cmd(&store, &workspace, &opts.positional[1..]),
            "model" => return handle_model_cmd(&store, &workspace, &opts.positional[1..]),
            "model-import-bridge" => {
                return handle_model_import_bridge_cmd(&store, &suite, &opts.positional[1..])
            }
            "model-siwc-bridge" => {
                return handle_model_siwc_bridge_cmd(&store, &db_path, &opts.positional[1..])
            }
            "mcp" => {
                return handle_mcp_cmd(&store, &workspace, &db_path, &opts.positional[1..], opts.json_mode)
            }
            "skills" | "skill" => return handle_skills_cmd(&store, &suite, &opts.positional[1..]),
            "memory" => return handle_memory_cmd(&store, &opts.positional[1..], opts.lang.as_deref()),
            "sessions" | "session" => {
                return handle_sessions_cmd(&store, &suite, &opts.positional[1..], opts.json_mode)
            }
            "plugin" | "plugins" => {
                return handle_plugin_cmd(&store, &suite, &db_path, &opts.positional[1..])
            }
            "modules" => return handle_modules_cmd(&suite, &opts.positional[1..]),
            "goal" => return handle_goal_cmd(&store, &suite, &opts, &opts.positional[1..]),
            "room" => return handle_room_cmd(&store, &suite, &opts, &opts.positional[1..]),
            "scheduler" => {
                return handle_scheduler_cmd(&store, &suite, &opts, &opts.positional[1..])
            }
            "wiki" => return handle_wiki_cmd(&store, &workspace, &opts, &opts.positional[1..]),
            "run" => {
                return handle_run_subcommand(
                    &store,
                    &suite,
                    &db_path,
                    &workspace,
                    &home,
                    &opts,
                    &opts.positional[1..],
                );
            }
            "web" => {
                return crate::web_server::run_web_server(
                    store,
                    suite,
                    &opts.positional[1..],
                    opts.json_mode,
                )
            }
            "server" | "daemon" => {
                let rest = &opts.positional[1..];
                let wants_http = rest.iter().any(|a| {
                    a == "--host"
                        || a == "--port"
                        || a.starts_with("--host=")
                        || a.starts_with("--port=")
                });
                if wants_http {
                    return crate::web_server::run_web_server(store, suite, rest, opts.json_mode);
                }
                return crate::daemon::run_daemon(store, suite, &db_path, rest);
            }
            "tui" => {
                return crate::tui::run_tui(
                    store,
                    suite,
                    &workspace,
                    TuiLaunchOptions {
                        db_path: db_path.clone(),
                        model: opts.model.clone(),
                        endpoint: opts.endpoint.clone(),
                        permission_profile: opts.permission_profile,
                        yes: opts.yes,
                        resume: opts.resume,
                        session_id: opts.session_id.clone(),
                        lang: opts.lang.clone(),
                    },
                )
            }
            "resume" => {
                let target_arg = opts
                    .positional
                    .get(1)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("latest"));
                let resolved_sid = if let Some(raw_id) = target_arg {
                    match resolve_session_id_prefix(&store, raw_id)? {
                        Some(sid) => Some(sid),
                        None => {
                            return Err(format!(
                                "session '{raw_id}' not found. Run 'nola sessions list' to inspect saved sessions."
                            ));
                        }
                    }
                } else {
                    opts.session_id.clone()
                };
                if io::stdin().is_terminal() && opts.prompt.is_none() && !opts.json_mode {
                    return crate::tui::run_tui(
                        store,
                        suite,
                        &workspace,
                        TuiLaunchOptions {
                            db_path: db_path.clone(),
                            model: opts.model.clone(),
                            endpoint: opts.endpoint.clone(),
                            permission_profile: opts.permission_profile,
                            yes: opts.yes,
                            resume: true,
                            session_id: resolved_sid,
                            lang: opts.lang.clone(),
                        },
                    );
                }
                let mut resume_opts = opts;
                resume_opts.resume = true;
                if let Some(sid) = resolved_sid {
                    resume_opts.session_id = Some(sid);
                }
                resume_opts.positional.clear();
                let Some(prompt) = resolve_prompt(&resume_opts)? else {
                    return Err("no prompt provided for non-interactive 'nola resume' (pass --prompt or run in a terminal)".into());
                };
                return execute_agent_turn(
                    &store,
                    &suite,
                    &db_path,
                    &workspace,
                    &home,
                    &resume_opts,
                    &prompt,
                    None,
                );
            }
            other if other.starts_with("--") && opts.double_dash_pos != Some(0) => {
                return Err(format!(
                    "unknown option '{other}'. Run 'nola --help' for usage."
                ));
            }
            _ => {}
        }
    }

    let prompt_text = resolve_prompt(&opts)?;
    let Some(prompt) = prompt_text else {
        if io::stdin().is_terminal() && !opts.json_mode {
            return crate::tui::run_tui(
                store,
                suite,
                &workspace,
                TuiLaunchOptions {
                    db_path: db_path.clone(),
                    model: opts.model.clone(),
                    endpoint: opts.endpoint.clone(),
                    permission_profile: opts.permission_profile,
                    yes: opts.yes,
                    resume: opts.resume,
                    session_id: opts.session_id.clone(),
                    lang: opts.lang.clone(),
                },
            );
        }
        return Err("no prompt provided on stdin or via --prompt".into());
    };

    execute_agent_turn(
        &store, &suite, &db_path, &workspace, &home, &opts, &prompt, None,
    )
}

fn resolve_profile(opts: &CliOptions) -> PermissionProfile {
    opts.permission_profile
        .or_else(|| opts.profile.as_deref().and_then(PermissionProfile::parse))
        .or_else(|| {
            std::env::var("NOLA_PERMISSION_PROFILE")
                .ok()
                .and_then(|s| PermissionProfile::parse(&s))
        })
        .or_else(|| opts.yes.then_some(PermissionProfile::AllowAll))
        .unwrap_or(PermissionProfile::Cautious)
}

fn resolve_network_allowed(opts: &CliOptions, cfg: &AppliedConfig) -> bool {
    let net_policy = opts
        .network_policy
        .as_deref()
        .or(cfg.network_policy.as_deref())
        .unwrap_or("allow");
    !net_policy.eq_ignore_ascii_case("deny")
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut i = 0;
    let mut end_of_options = false;
    while i < args.len() {
        let a = args[i].as_str();
        if end_of_options {
            opts.positional.push(a.to_string());
            i += 1;
            continue;
        }
        let active_subcmd = opts.positional.first().map(String::as_str);
        let in_non_agent_subcmd = matches!(
            active_subcmd,
            Some(
                "init"
                    | "config"
                    | "model"
                    | "model-import-bridge"
                    | "model-siwc-bridge"
                    | "mcp"
                    | "skills"
                    | "skill"
                    | "memory"
                    | "sessions"
                    | "session"
                    | "plugin"
                    | "plugins"
                    | "modules"
                    | "update"
                    | "wiki"
                    | "web"
                    | "server"
            )
        );
        let prev_takes_subcmd_value = opts.positional.last().is_some_and(|p| {
            matches!(
                p.as_str(),
                "--arg"
                    | "--command"
                    | "--name"
                    | "--url"
                    | "--id"
                    | "--version"
                    | "--entry"
                    | "--capability"
                    | "--to"
                    | "--sha256"
                    | "--socket"
                    | "--parent-pid"
                    | "--archive-incompatible-store"
                    | "--host"
                    | "--port"
                    | "--web-root"
                    | "--assets"
                    | "--transport"
                    | "--env"
                    | "--source"
                    | "--feed"
                    | "--target"
                    | "--objective"
                    | "--criteria"
                    | "--note"
                    | "--endpoint"
                    | "--model"
                    | "--model-name"
                    | "--protocol"
                    | "--provider"
                    | "--api-key"
                    | "--api-key-env"
                    | "--credential-ref"
                    | "--path"
                    | "--operation"
                    | "--op"
                    | "--plan-id"
                    | "--timeout"
                    | "--title"
                    | "--content"
                    | "--summary"
                    | "--kind"
                    | "--category"
                    | "--scope"
                    | "--tags"
                    | "--tag"
            )
        });
        if prev_takes_subcmd_value {
            opts.positional.push(a.to_string());
            i += 1;
            continue;
        }
        if a == "--" {
            end_of_options = true;
            opts.double_dash_pos = Some(opts.positional.len());
            i += 1;
            continue;
        }
        if in_non_agent_subcmd {
            match a {
                "--project" | "-C" => {
                    i += 1;
                    opts.project = Some(PathBuf::from(
                        args.get(i).ok_or("--project requires a directory")?,
                    ));
                }
                "--db" | "--database" => {
                    i += 1;
                    opts.db_path = Some(PathBuf::from(args.get(i).ok_or("--db requires a path")?));
                }
                "--json" => opts.json_mode = true,
                "--output" | "-o" => {
                    i += 1;
                    opts.output_file = Some(PathBuf::from(
                        args.get(i).ok_or("--output requires a file path")?,
                    ));
                }
                "--debug" => opts.debug = true,
                _ => opts.positional.push(a.to_string()),
            }
            i += 1;
            continue;
        }

        match a {
            "--project" | "-C" => {
                i += 1;
                opts.project = Some(PathBuf::from(
                    args.get(i).ok_or("--project requires a directory")?,
                ));
            }
            "--db" | "--database" => {
                i += 1;
                opts.db_path = Some(PathBuf::from(args.get(i).ok_or("--db requires a path")?));
            }
            "--json" => opts.json_mode = true,
            "--output-format" => {
                i += 1;
                let fmt = args.get(i).ok_or("--output-format requires a value")?;
                opts.json_mode = fmt == "json" || fmt == "stream-json";
            }
            "--json-schema" => {
                i += 1;
                opts.json_schema = Some(
                    args.get(i)
                        .ok_or("--json-schema requires JSON or file path")?
                        .clone(),
                );
            }
            "--lang" => {
                i += 1;
                opts.lang = Some(
                    args.get(i)
                        .ok_or("--lang requires a locale")?
                        .trim()
                        .to_string(),
                );
            }
            "--profile" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or("--profile requires a profile name")?
                    .trim()
                    .to_string();
                if raw.eq_ignore_ascii_case("accept_edits")
                    || raw.eq_ignore_ascii_case("accept-edits")
                {
                    return Err(PermissionProfile::parse_strict(&raw).unwrap_err());
                }
                opts.profile = Some(raw);
            }
            "--yes" | "-y" => opts.yes = true,
            "--permission-profile" => {
                i += 1;
                let raw = args.get(i).ok_or("--permission-profile requires a value")?;
                opts.permission_profile = Some(
                    PermissionProfile::parse(raw)
                        .ok_or_else(|| format!("unknown permission profile '{raw}'"))?,
                );
            }
            "--network-policy" => {
                i += 1;
                opts.network_policy = Some(
                    args.get(i)
                        .ok_or("--network-policy requires allow|ask|deny")?
                        .clone(),
                );
            }
            "--force-tool-set" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or("--force-tool-set requires auto|all|write")?
                    .to_ascii_lowercase();
                opts.force_tool_set = match raw.as_str() {
                    "auto" => ForceToolSet::Auto,
                    "write" => ForceToolSet::Write,
                    "all" => ForceToolSet::All,
                    other => {
                        return Err(format!(
                            "invalid --force-tool-set '{other}' (expected auto|write|all)"
                        ));
                    }
                };
            }
            "--session" => {
                i += 1;
                opts.session_id = Some(args.get(i).ok_or("--session requires an id")?.clone());
            }
            "--resume" | "-r" => opts.resume = true,
            "--continue" | "-c" => {
                opts.continue_last = true;
                opts.resume = true;
            }
            "--reasoning-effort" => {
                i += 1;
                opts.reasoning_effort = Some(
                    args.get(i)
                        .ok_or("--reasoning-effort requires a level (e.g. none|low|medium|high)")?
                        .trim()
                        .to_string(),
                );
            }
            "--no-tools" => opts.no_tools = true,
            "--output" | "-o" => {
                i += 1;
                opts.output_file = Some(PathBuf::from(
                    args.get(i).ok_or("--output requires a file path")?,
                ));
            }
            "--debug" => opts.debug = true,
            "--max-steps" | "--max-iterations" => {
                i += 1;
                let n: usize = args
                    .get(i)
                    .ok_or("--max-steps requires an integer")?
                    .parse()
                    .map_err(|_| "--max-steps must be an integer")?;
                opts.max_steps = Some(n);
            }
            "--prompt" | "-p" => {
                i += 1;
                opts.prompt = Some(args.get(i).ok_or("--prompt requires text")?.clone());
            }
            "--model" | "-m" => {
                i += 1;
                opts.model = Some(args.get(i).ok_or("--model requires a model id")?.clone());
            }
            "--endpoint" => {
                i += 1;
                opts.endpoint = Some(args.get(i).ok_or("--endpoint requires a URL")?.clone());
            }
            "--host-request-stdin" => opts.host_request_stdin = true,
            "--allowed-dir" | "--allow-dir" => {
                i += 1;
                opts.allowed_dirs.push(PathBuf::from(
                    args.get(i).ok_or("--allowed-dir requires a path")?,
                ));
            }
            "--skill-dir" => {
                i += 1;
                opts.skill_dirs.push(PathBuf::from(
                    args.get(i).ok_or("--skill-dir requires a path")?,
                ));
            }
            "--no-skills" => opts.no_skills = true,
            "--github-skill" => {
                i += 1;
                opts.github_skills
                    .push(args.get(i).ok_or("--github-skill requires an id")?.clone());
            }
            _ => opts.positional.push(a.to_string()),
        }
        i += 1;
    }
    Ok(opts)
}

fn resolve_session_id_prefix(store: &Store, query: &str) -> Result<Option<String>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(sess) = store
        .get_session(trimmed)
        .map_err(|e| format!("failed to look up session '{trimmed}': {e}"))?
    {
        return Ok(Some(sess.id));
    }
    let matches: Vec<String> = store
        .list_sessions(200)
        .map_err(|e| format!("failed to list sessions: {e}"))?
        .into_iter()
        .filter(|s| s.id.starts_with(trimmed))
        .map(|s| s.id)
        .collect();
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.into_iter().next().unwrap())),
        n => Err(format!(
            "session prefix '{trimmed}' is ambiguous ({n} matches); specify more characters"
        )),
    }
}

fn resolve_prompt(opts: &CliOptions) -> Result<Option<String>, String> {
    if let Some(p) = &opts.prompt {
        return Ok(Some(p.clone()));
    }
    if !opts.positional.is_empty() {
        return Ok(Some(opts.positional.join(" ")));
    }
    if !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        if !buf.trim().is_empty() {
            return Ok(Some(buf));
        }
    }
    Ok(None)
}

fn default_config_path() -> PathBuf {
    let home_dir = default_home_dir().join(".nola");
    let jsonc = home_dir.join("config.jsonc");
    if jsonc.exists() {
        return jsonc;
    }
    let json = home_dir.join("config.json");
    if json.exists() {
        return json;
    }
    jsonc
}

fn validate_config_file(path: &Path) -> Result<AppliedConfig, String> {
    let raw = read_config_file_safe(path)?;
    let clean = strip_jsonc(&raw);
    let cfg = parse_applied_config_json(&clean)
        .map_err(|e| format!("invalid config JSONC '{}': {e}", path.display()))?;

    let mut conn_ids = BTreeSet::new();
    for conn in &cfg.llm.connections {
        if conn.id.trim().is_empty() {
            return Err("connection 'id' must not be empty".into());
        }
        if !conn_ids.insert(conn.id.clone()) {
            return Err(format!("duplicate connection id '{}'", conn.id));
        }
        let mut model_ids = BTreeSet::new();
        for m in &conn.models {
            if m.id.trim().is_empty() {
                return Err(format!("empty model id in connection '{}'", conn.id));
            }
            if !model_ids.insert(m.id.clone()) {
                return Err(format!(
                    "duplicate model id '{}' in connection '{}'",
                    m.id, conn.id
                ));
            }
        }
    }

    let Some(def) = &cfg.llm.default_model else {
        return Err("missing required 'llm.default_model' selection".into());
    };
    let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == def.connection) else {
        return Err(format!(
            "default_model connection '{}' not found in llm.connections",
            def.connection
        ));
    };
    if def.model.trim().is_empty() {
        return Err("default_model.model must not be empty".into());
    }
    if !conn.models.is_empty() && !conn.models.iter().any(|m| m.id == def.model) {
        return Err(format!(
            "default_model '{}' not found in connection '{}'",
            def.model, conn.id
        ));
    }

    Ok(cfg)
}

fn reject_if_symlink(path: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to operate on symlink '{}'",
                path.display()
            ));
        }
    }
    Ok(())
}

fn resolve_default_config_path(workspace: &Path) -> PathBuf {
    discover_config_path(workspace).unwrap_or_else(default_config_path)
}

fn redacted_llm_json(cfg: &AppliedConfig) -> Value {
    redacted_applied_llm_config(cfg)
}

fn handle_init_cmd(workspace: &Path, args: &[String]) -> Result<u8, String> {
    let force = args.iter().any(|a| a == "--force");
    let config_dir = workspace.join(".nola");
    let config_path = config_dir.join("config.jsonc");
    reject_if_symlink(&config_dir)?;
    reject_if_symlink(&config_path)?;
    if config_path.exists() && !force {
        println!(
            "{}",
            json!({
                "ok": true,
                "created": false,
                "path": config_path.display().to_string(),
                "message": "configuration already exists (pass --force to overwrite)"
            })
        );
        return Ok(0);
    }
    fs::create_dir_all(&config_dir)
        .map_err(|e| format!("failed to create '{}': {e}", config_dir.display()))?;
    reject_if_symlink(&config_path)?;
    fs::write(&config_path, EXAMPLE_CONFIG_JSONC)
        .map_err(|e| format!("failed to write '{}': {e}", config_path.display()))?;
    println!(
        "{}",
        json!({
            "ok": true,
            "created": true,
            "path": config_path.display().to_string()
        })
    );
    Ok(0)
}

fn handle_config_cmd(store: &Store, workspace: &Path, args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("example") => {
            print!("{EXAMPLE_CONFIG_JSONC}");
            Ok(0)
        }
        Some("check") | None => {
            let path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| resolve_default_config_path(workspace));
            let cfg = validate_config_file(&path)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "valid": true,
                    "path": path.display().to_string(),
                    "default_model": cfg.llm.default_model,
                    "connections": cfg.llm.connections.len()
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("apply") => {
            let mut dry_run = false;
            let mut explicit_path: Option<PathBuf> = None;
            for a in &args[1..] {
                if a == "--dry-run" {
                    dry_run = true;
                } else if !a.starts_with('-') && explicit_path.is_none() {
                    explicit_path = Some(PathBuf::from(a));
                }
            }
            let path = explicit_path.unwrap_or_else(|| resolve_default_config_path(workspace));
            let cfg = validate_config_file(&path)?;
            if dry_run {
                let route = resolve_model_route(&cfg)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "dry_run": true,
                        "applied": false,
                        "path": path.display().to_string(),
                        "connection": route.connection_id,
                        "model": route.model,
                        "protocol": route.protocol.as_str(),
                        "endpoint": route.endpoint
                    }))
                    .unwrap()
                );
                return Ok(0);
            }
            let applied = apply_config_file(store, &path)?;
            let route = resolve_model_route(&applied)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "applied": true,
                    "path": path.display().to_string(),
                    "connection": route.connection_id,
                    "model": route.model,
                    "protocol": route.protocol.as_str(),
                    "endpoint": route.endpoint
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("edit") => {
            let path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| resolve_default_config_path(workspace));
            reject_if_symlink(&path)?;
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    reject_if_symlink(parent)?;
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                reject_if_symlink(&path)?;
                fs::write(&path, EXAMPLE_CONFIG_JSONC).map_err(|e| e.to_string())?;
            }
            let editor_cmd = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    ["nano", "vi"]
                        .iter()
                        .find(|bin| find_binary_on_path(bin).is_some())
                        .map(|s| s.to_string())
                })
                .ok_or_else(|| {
                    format!(
                        "no editor found (set $VISUAL or $EDITOR, or install nano/vi); config path: {}",
                        path.display()
                    )
                })?;
            let mut parts = editor_cmd.split_whitespace();
            let program = parts
                .next()
                .ok_or_else(|| "empty $VISUAL/$EDITOR command".to_string())?;
            let extra_args: Vec<&str> = parts.collect();
            let status = Command::new(program)
                .args(&extra_args)
                .arg(&path)
                .status()
                .map_err(|e| format!("failed to launch editor '{program}': {e}"))?;
            if !status.success() {
                return Err(format!("editor '{program}' exited with status {status}"));
            }
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown config subcommand '{other}' (expected check|apply|example|edit)"
        )),
    }
}

const CLI_USAGE: &str = "Nola v2 (Lean 8-Crate Full-Capability Architecture)\n\n\
         Usage:\n  \
           nola [options] [prompt]\n  \
           nola run [--json] [--host-request-stdin] [--session <id>] [--continue] [--project <dir>] [-m <model>] [--endpoint <url>] [--reasoning-effort <lvl>] [--profile <name>] [--no-tools] [--output <file>] [--lang <locale>] [--debug] [--allow-dir <dir>] [--no-skills] [--github-skill <id>]\n  \
           nola init [--force]\n  \
           nola config [check [path] | apply [path] [--dry-run] | example | edit [path]]\n  \
           nola model [list | connections | discover [conn] [--save] | configure ... | import <path> | probe [conn] | apply-config [path] | acquire <engine-status|setup-engine|hardware|recommend|confirm|remove>]\n  \
           nola mcp [list | add <id> --transport <stdio|http|sse> ... | remove <id> | auth <id> [--status]]\n  \
           nola skills [list | find <query> | install <owner/repo|url> | enable <name> | disable <name>]\n  \
           nola memory [list | create [--title <t>] [--content <c>] [--summary <s>] [--kind <k>] [--scope <s>] [--tags <a,b>] [--id <id>] | revise <id> [flags] | delete <id>]\n  \
           nola plugin [list | install <spec> | enable <id> | disable <id> | remove <id> | desktop-pages [id] | desktop-library | desktop-manage [<rt> <prof>] <action> [src] | pi | dsh]\n  \
           nola sessions [list | show <id> | part <id> <seq> | sources <id> | delete <id> | backup <dest>]\n  \
           nola goal [list | create <title> | status <id> | run <id> | pause <id> | cancel <id>]\n  \
           nola room [list | send <room_id> <message> [--to <participant_id>]]\n  \
           nola scheduler [list | tick]\n  \
           nola update [check [manifest_url] | verify-feed --source <path> --feed <path> | download <absolute-directory> | download <url> <dest_dir> --sha256 <hex>]\n  \
           nola wiki [workspace] [--json] [--output <file>]\n  \
           nola modules <kind|skills>\n  \
           nola version [--json]\n  \
           nola web [--host 127.0.0.1] [--port 5001] [--web-root <dir>] [--json] | --connect-host --help\n  \
           nola server [--socket <path>] [--parent-pid <pid>] | --host <addr> --port <port>\n  \
           nola tui [--db <path>] [-m <model>] [--lang <locale>] [--permission-profile <profile>] [-y] [--resume]\n  \
           nola resume [session-id|prefix] [--db <path>] [-m <model>] [--lang <locale>] [-y]";

fn print_help() { println!("{CLI_USAGE}"); }

fn print_command_help(cmd: &str) {
    let canonical = match cmd { "daemon" => "server", "session" => "sessions", "skill" => "skills", "plugins" => "plugin", other => other };
    let prefix = format!("nola {canonical} ");
    if let Some(line) = CLI_USAGE.lines().map(str::trim).find(|s| s.starts_with(&prefix)) {
        println!("{line}");
    } else {
        print_help();
    }
}

#[cfg(test)]
mod tests;
