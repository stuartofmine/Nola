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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::{
    register_planning_tools, register_subagent_tools, AgentEngine, AgentEvent, AgentRunConfig,
    ApprovalCallback, EffectivePolicy, ForceToolSet, ModelCaller,
    PlanningState, SubagentManager, UserInputCallback,
};
use nola_modules::local_models_plugins::{
    find_binary_on_path, install_plugin_package, active_desktop_plugin_pages, list_harness_plugins,
    probe_engine_status, probe_hardware, recommend_local_models, reconcile_enabled_plugins,
    remove_managed_engine_runtime, run_engine_setup_with_opt_in_and_variant, ModelDownloadManager,
    ModelDownloadPlan, KIND_LOCAL_MODEL, KIND_PLUGIN,
};
use nola_modules::{
    check_for_update, download_update_package, list_data_source_usage, AutomationScheduler,
    ExtendedGoalRecord, ModulesSuite,
};
use nola_store::{Store, Vault, PROTOCOL_VERSION};
use nola_tools::{OutputStore, SandboxMode, ToolContext, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, GoalStatus, HostCapabilities, LocalModelRecord,
    ModelProtocol, ModelRouteConfig, PermissionProfile, PluginRecord,
};
use serde_json::{json, Value};

use crate::config::{
    apply_config_file, bind_store_vault_path, default_db_path, default_home_dir,
    default_vault_path, discover_config_path, load_active_config,
    parse_applied_config_json, read_config_file_safe, redacted_applied_llm_config,
    fallback_resolver, resolve_model_route, save_applied_config, strip_jsonc, AppliedConfig,
    ConnectionConfig, DefaultModelSelection, ModelEntry, DEFAULT_CONFIG_TEMPLATE,
};
use crate::tui::i18n::TuiLocale;
use crate::tui::TuiLaunchOptions;

mod domain_cmds;
mod channel_cmd;
mod model_cmd;
mod model_import;
pub(crate) mod model_siwc;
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

const EXAMPLE_CONFIG_JSONC: &str = DEFAULT_CONFIG_TEMPLATE;

#[derive(Debug, Default)]
struct CliOptions {
    project: Option<PathBuf>,
    config_file: Option<PathBuf>,
    db_path: Option<PathBuf>,
    atif_trajectory: Option<PathBuf>,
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
            | "config"
            | "sessions"
            | "update"
            | "web"
            | "tui"
            // Internal host/app runtime bridges (not advertised as user CLI shortcuts):
            | "session"
            | "server"
            | "daemon"
            | "run"
            | "model"
            | "model-import-bridge"
            | "model-siwc-bridge"
            | "memory"
            | "plugin"
            | "scheduler"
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
        // A subcommand-style help lookup must not accidentally become a paid chat turn.
        if opts.double_dash_pos.is_none() && rest.len() == 1
            && matches!(rest[0].as_str(), "--help" | "-h")
            && cmd.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            print_help();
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
                let with_usage = rest.iter().any(|a| a == "--with-usage");
                println!(
                    "{}",
                    json!(crate::execution_backends::inventory_with_usage(false, with_usage))
                );
                return Ok(0);
            }
            "--execution-backends-usage" => {
                let force = rest.iter().any(|a| a == "--refresh");
                println!(
                    "{}",
                    json!({ "backends": crate::execution_backends::query_usage(None, force) })
                );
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

    let workspace = resolve_workspace_root(opts.project.as_deref());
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
            "config" => {
                return handle_config_cmd(
                    &store,
                    &workspace,
                    &opts.positional[1..],
                    opts.lang.as_deref(),
                )
            }
            "sessions" | "session" => {
                return handle_sessions_cmd(&store, &suite, &opts.positional[1..], opts.json_mode)
            }
            "web" => {
                return crate::web_server::run_web_server(
                    store,
                    suite,
                    &opts.positional[1..],
                    opts.json_mode,
                )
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
            // Internal native-app / host runtime bridges:
            "model" => return handle_model_cmd(&store, &workspace, &opts.positional[1..]),
            "channel" | "channels" => {
                return channel_cmd::handle_channel_cmd(
                    &store,
                    &suite,
                    &db_path,
                    &workspace,
                    &opts.positional[1..],
                )
            }
            "model-import-bridge" => {
                return handle_model_import_bridge_cmd(&store, &suite, &opts.positional[1..])
            }
            "model-siwc-bridge" => {
                return handle_model_siwc_bridge_cmd(&store, &db_path, &opts.positional[1..])
            }
            "memory" => return handle_memory_cmd(&store, &opts.positional[1..], opts.lang.as_deref()),
            "plugin" => {
                return handle_plugin_cmd(&store, &suite, &db_path, &opts.positional[1..])
            }
            "scheduler" => {
                return handle_scheduler_cmd(&store, &suite, &opts, &opts.positional[1..])
            }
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
            other if other.starts_with("--") && opts.double_dash_pos != Some(0) => {
                return Err(format!(
                    "unknown option '{other}'. Run 'nola --help' for usage."
                ));
            }
            other => {
                return Err(format!(
                    "unknown command '{other}'. Direct prompts from command-line arguments are not supported; run 'nola' to open the interactive TUI, or 'nola --help' for available commands."
                ));
            }
        }
    }

    if opts.prompt.is_some() {
        return Err(
            "direct prompts via --prompt/-p are not supported on the top-level CLI; run 'nola' to open the interactive TUI."
                .into(),
        );
    }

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

    Err(
        "interactive terminal required; direct stdin prompts are not supported. Run 'nola' in a TTY or 'nola web' to start the Web UI."
            .into(),
    )
}

fn resolve_explicit_cli_profile(opts: &CliOptions) -> Option<PermissionProfile> {
    opts.permission_profile
        .or_else(|| opts.profile.as_deref().and_then(PermissionProfile::parse))
        .or_else(|| {
            std::env::var("NOLA_PERMISSION_PROFILE")
                .ok()
                .and_then(|s| PermissionProfile::parse(&s))
        })
        .or_else(|| opts.yes.then_some(PermissionProfile::AllowAll))
}

fn resolve_profile(opts: &CliOptions) -> PermissionProfile {
    resolve_explicit_cli_profile(opts).unwrap_or(PermissionProfile::WorkspaceAuto)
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
                "config"
                    | "model"
                    | "model-import-bridge"
                    | "model-siwc-bridge"
                    | "memory"
                    | "sessions"
                    | "session"
                    | "plugin"
                    | "update"
                    | "web"
                    | "server"
                    | "daemon"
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
            "--config" => {
                i += 1;
                opts.config_file = Some(PathBuf::from(
                    args.get(i).ok_or("--config requires a file path")?,
                ));
            }
            "--atif-trajectory" => {
                i += 1;
                opts.atif_trajectory = Some(PathBuf::from(
                    args.get(i)
                        .ok_or("--atif-trajectory requires a file path")?,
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
        if cfg.llm.connections.is_empty() {
            return Err(format!(
                "no active model configured in '{}' (example template is commented out; run 'nola config' for interactive setup or uncomment a model)",
                path.display()
            ));
        }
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
            "commented_template": true,
            "path": config_path.display().to_string(),
            "message": "created commented config template (example model: gpt-6.2-sol); run 'nola config' for interactive setup or uncomment a connection"
        })
    );
    Ok(0)
}

struct WizardPreset {
    id: &'static str,
    label: &'static str,
    endpoint: &'static str,
    protocol: &'static str,
    model: &'static str,
    env_var: &'static str,
    context_window: usize,
    max_output_tokens: usize,
}

const WIZARD_PRESETS: [WizardPreset; 4] = [
    WizardPreset {
        id: "openai",
        label: "OpenAI (gpt-6.2-sol, responses)",
        endpoint: "https://api.openai.com/v1",
        protocol: "responses",
        model: "gpt-6.2-sol",
        env_var: "OPENAI_API_KEY",
        context_window: 1_050_000,
        max_output_tokens: 128_000,
    },
    WizardPreset {
        id: "anthropic",
        label: "Anthropic (claude-sonnet-4-6)",
        endpoint: "https://api.anthropic.com/v1",
        protocol: "anthropic",
        model: "claude-sonnet-4-6",
        env_var: "ANTHROPIC_API_KEY",
        context_window: 200_000,
        max_output_tokens: 64_000,
    },
    WizardPreset {
        id: "gemini",
        label: "Gemini (gemini-2.5-pro)",
        endpoint: "https://generativelanguage.googleapis.com/v1beta",
        protocol: "gemini",
        model: "gemini-2.5-pro",
        env_var: "GEMINI_API_KEY",
        context_window: 1_048_576,
        max_output_tokens: 65_536,
    },
    WizardPreset {
        id: "custom",
        label: "OpenAI-Compatible / Custom (chat_completions)",
        endpoint: "https://api.openai.com/v1",
        protocol: "chat_completions",
        model: "gpt-6.2-sol",
        env_var: "OPENAI_API_KEY",
        context_window: 128_000,
        max_output_tokens: 16_384,
    },
];

fn is_env_var_identifier(input: &str) -> bool {
    let bytes = input.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn prompt_wizard_line(
    reader: &mut dyn BufRead,
    prompt: &str,
    default: Option<&str>,
    locale: TuiLocale,
) -> Result<String, String> {
    let mut stdout = io::stdout();
    if let Some(def) = default {
        write!(stdout, "{prompt} [{def}]: ").map_err(|e| e.to_string())?;
    } else {
        write!(stdout, "{prompt}: ").map_err(|e| e.to_string())?;
    }
    stdout.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if n == 0 {
        return Err(locale
            .pick([
                "configuration cancelled (EOF)",
                "已取消配置（EOF）",
                "已取消設定（EOF）",
                "設定がキャンセルされました（EOF）",
                "설정이 취소되었습니다 (EOF)",
                "Konfiguration abgebrochen (EOF)",
                "configuración cancelada (EOF)",
                "configuration annulée (EOF)",
                "настройка отменена (EOF)",
            ])
            .into());
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.unwrap_or("").to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

fn render_wizard_config_jsonc(
    conn_id: &str,
    endpoint: &str,
    protocol: &str,
    model_id: &str,
    context_window: usize,
    max_output_tokens: usize,
    api_key_env: Option<&str>,
    stored_in_vault: bool,
) -> String {
    let auth_line = if let Some(env_name) = api_key_env {
        format!(
            "        \"api_key_env\": {},\n",
            serde_json::to_string(env_name).unwrap_or_else(|_| "\"OPENAI_API_KEY\"".into())
        )
    } else if stored_in_vault {
        "        // API key is stored securely in Nola's encrypted Vault.\n".to_string()
    } else {
        String::new()
    };
    format!(
        "{{\n  // Generated by `nola config` interactive setup (JSONC supported)\n  \"llm\": {{\n    \"default_model\": {{\n      \"connection\": {conn_json},\n      \"model\": {model_json},\n    }},\n    \"connections\": [\n      {{\n        \"id\": {conn_json},\n        \"endpoint\": {endpoint_json},\n        \"protocol\": {protocol_json},\n{auth_line}        \"models\": [\n          {{\n            \"id\": {model_json},\n            \"context_window\": {context_window},\n            \"max_output_tokens\": {max_output_tokens},\n          }},\n        ],\n      }},\n    ],\n  }},\n  \"network_policy\": \"allow\",\n  \"max_iterations\": 0,\n  \"instructions\": [],\n}}\n",
        conn_json = serde_json::to_string(conn_id).unwrap_or_else(|_| "\"openai\"".into()),
        model_json = serde_json::to_string(model_id).unwrap_or_else(|_| "\"gpt-6.2-sol\"".into()),
        endpoint_json = serde_json::to_string(endpoint).unwrap_or_else(|_| "\"https://api.openai.com/v1\"".into()),
        protocol_json = serde_json::to_string(protocol).unwrap_or_else(|_| "\"responses\"".into()),
    )
}

fn run_interactive_config_wizard(store: &Store, locale: TuiLocale) -> Result<u8, String> {
    let mut reader = BufReader::new(io::stdin());
    println!(
        "\n{}",
        locale.pick([
            "No model is configured yet. Let's set up your first model:",
            "当前尚未配置模型，下面将引导你完成首个模型配置：",
            "目前尚未設定模型，以下將引導你完成第一個模型設定：",
            "モデルがまだ設定されていません。最初のモデルを設定しましょう：",
            "아직 설정된 모델이 없습니다. 첫 번째 모델을 설정합니다:",
            "Es ist noch kein Modell konfiguriert. Richten wir dein erstes Modell ein:",
            "Aún no hay ningún modelo configurado. Configuremos tu primer modelo:",
            "Aucun modèle n'est encore configuré. Configurons votre premier modèle :",
            "Модель ещё не настроена. Настроим вашу первую модель:",
        ])
    );
    for (idx, preset) in WIZARD_PRESETS.iter().enumerate() {
        let label = if preset.id == "custom" {
            locale.pick([
                "OpenAI-Compatible / Custom (chat_completions)",
                "OpenAI 兼容 / 自定义 (chat_completions)",
                "OpenAI 相容 / 自訂 (chat_completions)",
                "OpenAI 互換 / カスタム (chat_completions)",
                "OpenAI 호환 / 사용자 지정 (chat_completions)",
                "OpenAI-kompatibel / Benutzerdefiniert (chat_completions)",
                "Compatible con OpenAI / Personalizado (chat_completions)",
                "Compatible OpenAI / Personnalisé (chat_completions)",
                "OpenAI-совместимый / Пользовательский (chat_completions)",
            ])
        } else {
            preset.label
        };
        println!("  {}. {}", idx + 1, label);
    }

    let choice_raw = prompt_wizard_line(
        &mut reader,
        locale.pick([
            "Choose provider (1-4)",
            "选择服务商 (1-4)",
            "選擇服務商 (1-4)",
            "プロバイダーを選択 (1-4)",
            "공급자 선택 (1-4)",
            "Anbieter wählen (1-4)",
            "Elige proveedor (1-4)",
            "Choisissez le fournisseur (1-4)",
            "Выберите провайдера (1-4)",
        ]),
        Some("1"),
        locale,
    )?;
    let preset_idx = choice_raw
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=WIZARD_PRESETS.len()).contains(n))
        .map(|n| n - 1)
        .unwrap_or(0);
    let preset = &WIZARD_PRESETS[preset_idx];

    let endpoint = prompt_wizard_line(
        &mut reader,
        locale.pick([
            "API Endpoint",
            "API 接口地址 (Endpoint)",
            "API 端點位址 (Endpoint)",
            "API エンドポイント",
            "API 엔드포인트",
            "API-Endpunkt",
            "Endpoint de API",
            "Point de terminaison API",
            "URL API (Endpoint)",
        ]),
        Some(preset.endpoint),
        locale,
    )?;
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        return Err(format!(
            "invalid API endpoint '{endpoint}' (must start with http:// or https://)"
        ));
    }

    let model_id = prompt_wizard_line(
        &mut reader,
        locale.pick([
            "Model ID",
            "模型 ID",
            "模型 ID",
            "モデル ID",
            "모델 ID",
            "Modell-ID",
            "ID del modelo",
            "ID du modèle",
            "ID модели",
        ]),
        Some(preset.model),
        locale,
    )?;
    if model_id.trim().is_empty() {
        return Err("model id must not be empty".into());
    }

    let default_auth = format!("env:{}", preset.env_var);
    let auth_input = prompt_wizard_line(
        &mut reader,
        locale.pick([
            "API Key or env var (prefix with env: or $)",
            "API Key 或环境变量（请以 env: 或 $ 开头）",
            "API Key 或環境變數（請以 env: 或 $ 開頭）",
            "API キーまたは環境変数（env: または $ で開始）",
            "API 키 또는 환경 변수(env: 또는 $ 접두사 사용)",
            "API-Schlüssel oder Umgebungsvariable (mit env: oder $)",
            "Clave API o variable de entorno (con prefijo env: o $)",
            "Clé API ou variable d'environnement (préfixe env: ou $)",
            "API-ключ или переменная окружения (с префиксом env: или $)",
        ]),
        Some(default_auth.as_str()),
        locale,
    )?;

    let (api_key_env, api_key) = if let Some(raw_var) = auth_input
        .strip_prefix("env:")
        .or_else(|| auth_input.strip_prefix('$'))
    {
        let var = raw_var.trim();
        if var.is_empty() || !is_env_var_identifier(var) {
            return Err(format!(
                "invalid environment variable name '{}'",
                auth_input.trim()
            ));
        }
        (Some(var.to_string()), None)
    } else if auth_input.trim().is_empty() {
        return Err("API key or environment variable must not be empty".into());
    } else {
        (None, Some(auth_input.clone()))
    };

    let mut applied = load_active_config(store);
    applied.llm.connections.retain(|c| c.id != preset.id);
    applied.llm.connections.push(ConnectionConfig {
        id: preset.id.to_string(),
        endpoint: endpoint.clone(),
        protocol: Some(preset.protocol.to_string()),
        provider: Some(preset.id.to_string()),
        api_key: api_key.clone(),
        api_key_env: api_key_env.clone(),
        headers: Default::default(),
        models: vec![ModelEntry {
            id: model_id.clone(),
            context_window: Some(preset.context_window),
            max_output_tokens: Some(preset.max_output_tokens),
            ..Default::default()
        }],
    });
    applied.llm.default_model = Some(DefaultModelSelection {
        connection: preset.id.to_string(),
        model: model_id.clone(),
    });
    save_applied_config(store, &applied)?;

    let config_path = default_config_path();
    reject_if_symlink(&config_path)?;
    if let Some(parent) = config_path.parent() {
        reject_if_symlink(parent)?;
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    let jsonc = if config_path.exists() {
        let existing_raw = fs::read_to_string(&config_path)
            .map_err(|e| format!("failed to read '{}': {e}", config_path.display()))?;
        if existing_raw.trim().is_empty() {
            render_wizard_config_jsonc(
                preset.id,
                &endpoint,
                preset.protocol,
                &model_id,
                preset.context_window,
                preset.max_output_tokens,
                api_key_env.as_deref(),
                api_key.is_some(),
            )
        } else {
            let clean = strip_jsonc(&existing_raw);
            let mut root: Value = serde_json::from_str(&clean).map_err(|e| {
                format!(
                    "failed to parse existing '{}' while merging wizard config: {e}",
                    config_path.display()
                )
            })?;
            let root_obj = root.as_object_mut().ok_or_else(|| {
                format!(
                    "existing '{}' must be a JSON object",
                    config_path.display()
                )
            })?;
            let llm_entry = root_obj
                .entry("llm".to_string())
                .or_insert_with(|| json!({}));
            if !llm_entry.is_object() {
                *llm_entry = json!({});
            }
            let llm_obj = llm_entry.as_object_mut().expect("llm object");
            llm_obj.insert(
                "default_model".to_string(),
                json!({
                    "connection": preset.id,
                    "model": model_id,
                }),
            );
            let conns_entry = llm_obj
                .entry("connections".to_string())
                .or_insert_with(|| json!([]));
            if !conns_entry.is_array() {
                *conns_entry = json!([]);
            }
            let conns = conns_entry.as_array_mut().expect("connections array");
            conns.retain(|c| c.get("id").and_then(Value::as_str) != Some(preset.id));
            let mut new_conn = json!({
                "id": preset.id,
                "endpoint": endpoint,
                "protocol": preset.protocol,
                "models": [
                    {
                        "id": model_id,
                        "context_window": preset.context_window,
                        "max_output_tokens": preset.max_output_tokens,
                    }
                ],
            });
            if let Some(env_name) = api_key_env.as_deref() {
                new_conn["api_key_env"] = json!(env_name);
            }
            conns.push(new_conn);
            let mut rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("failed to serialize merged config: {e}"))?;
            rendered.push('\n');
            rendered
        }
    } else {
        render_wizard_config_jsonc(
            preset.id,
            &endpoint,
            preset.protocol,
            &model_id,
            preset.context_window,
            preset.max_output_tokens,
            api_key_env.as_deref(),
            api_key.is_some(),
        )
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&config_path)
        .map_err(|e| format!("failed to write '{}': {e}", config_path.display()))?;
    file.write_all(jsonc.as_bytes())
        .map_err(|e| format!("failed to write '{}': {e}", config_path.display()))?;

    println!(
        "\n{} {} ({}/{})",
        locale.pick([
            "Saved and applied model config:",
            "已保存并生效模型配置：",
            "已儲存並套用模型設定：",
            "モデル設定を保存して適用しました：",
            "모델 설정을 저장하고 적용했습니다:",
            "Modellkonfiguration gespeichert und angewendet:",
            "Configuración de modelo guardada y aplicada:",
            "Configuration du modèle enregistrée et appliquée :",
            "Конфигурация модели сохранена и применена:",
        ]),
        config_path.display(),
        preset.id,
        model_id,
    );
    if let Some(env_name) = &api_key_env {
        if std::env::var(env_name)
            .ok()
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
        {
            println!(
                "{} export {env_name}=\"<your-api-key>\"",
                locale.pick([
                    "Hint: export your key before chatting:",
                    "提示：对话前请先设置环境变量：",
                    "提示：對話前請先設定環境變數：",
                    "ヒント：会話前に環境変数を設定してください：",
                    "팁: 대화 전에 환경 변수를 설정하세요:",
                    "Hinweis: API-Schlüssel vor dem Chat exportieren:",
                    "Sugerencia: exporta tu clave antes de chatear:",
                    "Astuce : exportez votre clé avant de discuter :",
                    "Подсказка: задайте переменную окружения перед началом чата:",
                ])
            );
        }
    }
    Ok(0)
}

fn handle_config_cmd(
    store: &Store,
    workspace: &Path,
    args: &[String],
    lang: Option<&str>,
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("init") => handle_init_cmd(workspace, &args[1..]),
        Some("example") => {
            print!("{EXAMPLE_CONFIG_JSONC}");
            Ok(0)
        }
        None => {
            let path = resolve_default_config_path(workspace);
            if path.exists() {
                if let Ok(cfg) = validate_config_file(&path) {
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
                    return Ok(0);
                }
            }
            let active = load_active_config(store);
            if !active.llm.connections.is_empty() && active.llm.default_model.is_some() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "valid": true,
                        "source": "store",
                        "default_model": active.llm.default_model,
                        "connections": active.llm.connections.len()
                    }))
                    .unwrap()
                );
                return Ok(0);
            }
            let force_interactive = std::env::var("NOLA_FORCE_INTERACTIVE_CONFIG")
                .ok()
                .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0");
            if io::stdin().is_terminal() || force_interactive {
                let locale = TuiLocale::from_env_or_override(lang, None);
                return run_interactive_config_wizard(store, locale);
            }
            Err(format!(
                "no active model configured (run 'nola config' in an interactive terminal or edit '{}')",
                path.display()
            ))
        }
        Some("check") => {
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
            "unknown config subcommand '{other}' (expected init|check|apply|example|edit)"
        )),
    }
}

const CLI_USAGE: &str = "Nola v2 — Local-First Personal AI Assistant\n\n\
         Usage:\n  \
           nola [--resume] [--session <id>] [-m <model>] [--permission-profile <profile>] [--lang <locale>] [--project <dir>] [--db <path>]\n  \
           nola web [--host 127.0.0.1] [--port 5001] [--web-root <dir>] [--json]\n  \
           nola channel [list | add <telegram|feishu|weixin> ... | approve <id> <code> | remove <id> | run]\n  \
           nola config [init [--force] | check [path] | apply [path] [--dry-run] | example | edit [path]]\n  \
           nola sessions [list | show <id> | delete <id> | backup <dest>]\n  \
           nola update [check [manifest_url] | download <dest_dir>]\n  \
           nola version [--json]\n  \
           nola help";

fn print_help() { println!("{CLI_USAGE}"); }

fn print_command_help(cmd: &str) {
    let prefix = format!("nola {cmd} ");
    if let Some(line) = CLI_USAGE.lines().map(str::trim).find(|s| s.starts_with(&prefix)) {
        println!("{line}");
    } else {
        print_help();
    }
}

fn resolve_workspace_root(project_opt: Option<&Path>) -> PathBuf {
    let candidate = project_opt
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os("NOLA_PROJECT_ROOT")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    if candidate.parent().is_none() || candidate == Path::new("/") {
        let scratch = default_home_dir().join("scratch");
        if fs::create_dir_all(&scratch).is_ok() {
            return scratch;
        }
        let fallback = std::env::temp_dir().join("nola-scratch");
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    candidate
}
