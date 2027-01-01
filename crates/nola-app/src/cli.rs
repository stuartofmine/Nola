// SPDX-License-Identifier: AGPL-3.0-only
//! Unified CLI command router supporting headless JSON/text runs, macOS `nola run`,
//! config validation/apply, redacted model management & probing, MCP, skills, plugins,
//! sessions, TUI, WebHost, and UDS daemon.

use std::collections::{BTreeMap, BTreeSet};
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
use nola_tools::{SandboxMode, ToolContext, ToolRegistry};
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

mod agent_cmd;
mod domain_cmds;
mod channel_cmd;
mod help;
mod mcp_serve_cmd;
mod model_cmd;
mod model_import;
pub(crate) mod model_siwc;
mod output;
mod plugin_cmd;
mod project_cmd;
mod relay_cmd;
mod run_turn;
mod verify_cmd;
mod worker_cmd;
pub(crate) use worker_cmd::desktop_worker_slots;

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
    backend: Option<String>,
    endpoint: Option<String>,
    reasoning_effort: Option<String>,
    no_tools: bool,
    read_only: bool,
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

const SHARED_VALUE_FLAGS: &[&str] = &[
    "--arg", "--command", "--name", "--url", "--id", "--version", "--entry", "--capability",
    "--to", "--sha256", "--socket", "--parent-pid", "--host", "--port", "--web-root", "--assets",
    "--transport", "--env", "--source", "--feed", "--target", "--objective", "--criteria", "--note",
    "--endpoint", "--model", "--model-name", "--protocol", "--provider", "--api-key",
    "--api-key-env", "--credential-ref", "--path", "--operation", "--op", "--plan-id", "--timeout",
    "--header",
];

fn looks_like_option(word: &str) -> bool {
    let name = word.trim_start_matches('-');
    name.len() < word.len() && name.starts_with(|c: char| c.is_ascii_alphabetic()) && !word.contains(char::is_whitespace)
}

fn subcommand_wants_help(cmd: &str, rest: &[String], double_dash_pos: Option<usize>) -> bool {
    let limit = double_dash_pos.map_or(rest.len(), |pos| pos.saturating_sub(1));
    let scan = &rest[..limit.min(rest.len())];
    if matches!(scan.first().map(String::as_str), Some("--help" | "-h")) { return true; }
    if cmd == "run" { return false; }
    let mut skip_next = false;
    for a in scan {
        if skip_next { skip_next = false; continue; }
        if SHARED_VALUE_FLAGS.contains(&a.as_str()) || matches!(a.as_str(), "--output" | "-o") {
            skip_next = true;
            continue;
        }
        if a == "--help" || a == "-h" { return true; }
    }
    false
}

fn tui_launch_opts(db_path: &Path, opts: &CliOptions) -> TuiLaunchOptions {
    TuiLaunchOptions {
        db_path: db_path.to_path_buf(),
        model: opts.model.clone(),
        endpoint: opts.endpoint.clone(),
        permission_profile: resolve_explicit_cli_profile(opts),
        network_policy: opts.network_policy.clone(),
        yes: opts.yes,
        resume: opts.resume,
        session_id: opts.session_id.clone(),
        lang: opts.lang.clone(),
    }
}

/// A person reads the reason in their own language, a program gets it as it is.
pub fn error_for_reader(error: &str) -> String {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() { crate::reasons::explain(error, crate::tui::i18n::TuiLocale::detect()) } else { error.to_owned() }
}

pub fn run_with_args(args: &[String]) -> Result<u8, String> {
    if let Some(result) = crate::web_server::tailcat_client::run_if_requested(args) { return result.map(|_| 0); }
    if args == ["--internal-verification-runner"] {
        return worker_cmd::runner_main();
    }
    let opts = parse_args(args)?;
    if opts.json_mode { output::use_json(); }

    if let Some(cmd) = opts.positional.first().map(String::as_str) {
        let rest = &opts.positional[1..];
        if opts.double_dash_pos.is_none() {
            if let Some(result) = crate::web_server::tailcat_client::run_if_requested(&opts.positional) { return result.map(|_| 0); }
        }
        if opts.double_dash_pos != Some(0) && help::exists(cmd) && subcommand_wants_help(cmd, rest, opts.double_dash_pos) {
            print_command_help(cmd, opts.lang.as_deref());
            return Ok(0);
        }
        if opts.double_dash_pos.is_none() && rest.len() == 1 && matches!(rest[0].as_str(), "--help" | "-h")
            && cmd.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            print_command_help(cmd, opts.lang.as_deref());
            return Ok(0);
        }
        match cmd {
            "worker" => return worker_cmd::handle_worker_cmd_with_lang(rest, opts.lang.as_deref()),
            "help" | "--help" | "-h" => { print_command_help(rest.first().map_or("", String::as_str), opts.lang.as_deref()); return Ok(0); }
            "version" | "--version" | "-V" => {
                let ver = env!("CARGO_PKG_VERSION");
                if opts.json_mode {
                    println!("{}", json!({ "name": "nola", "version": ver, "protocol_version": PROTOCOL_VERSION }));
                } else {
                    println!("nola {ver}");
                }
                return Ok(0);
            }
            "--list-execution-backends" => {
                let with_usage = rest.iter().any(|a| a == "--with-usage");
                println!("{}", json!(crate::execution_backends::inventory_with_usage(false, with_usage)));
                return Ok(0);
            }
            "--execution-backends-usage" => {
                let force = rest.iter().any(|a| a == "--refresh");
                println!("{}", json!({ "backends": crate::execution_backends::query_usage(None, force) }));
                return Ok(0);
            }
            "config" if rest.first().map(String::as_str) == Some("example") => { print!("{EXAMPLE_CONFIG_JSONC}"); return Ok(0); }
            "update" => return handle_update_cmd(rest),
            "completion" => {
                let shell = rest.first().map_or("", String::as_str);
                print!("{}", help::completion(shell).ok_or("usage: nola completion <bash | zsh | fish>")?);
                return Ok(0);
            }
            _ => {}
        }
    }

    let workspace = resolve_workspace_root(opts.project.as_deref());
    if let Some(ref cfg_path) = opts.config_file {
        let resolved_cfg = if cfg_path.is_absolute() {
            cfg_path.clone()
        } else {
            workspace.join(cfg_path)
        };
        let _ = crate::config::read_config_file_safe(&resolved_cfg)?;
        std::env::set_var("NOLA_CONFIG", &resolved_cfg);
    }
    let db_path = opts.db_path.clone().unwrap_or_else(default_db_path);
    if opts.db_path.is_some() || std::env::var_os("NOLA_DB_PATH").is_none() {
        std::env::set_var("NOLA_DB_PATH", &db_path);
    }
    let is_server_cmd = matches!(opts.positional.first().map(String::as_str), Some("server" | "daemon"));
    let archive_incompatible_dir = is_server_cmd.then(|| {
        let rest = &opts.positional[1..];
        let (mut found, mut idx) = (None, 0);
        while idx < rest.len() {
            if rest[idx] == "--archive-incompatible-store" {
                found = rest.get(idx + 1).map(PathBuf::from);
                idx += 2;
            } else if let Some(val) = rest[idx].strip_prefix("--archive-incompatible-store=") {
                found = Some(PathBuf::from(val));
                idx += 1;
            } else { idx += 1; }
        }
        found
    }).flatten();

    let store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(first_err) => {
            let err_text = first_err.to_string();
            let is_incompatible = ["unsupported database schema", "user_version", "incompatible", "file is not a database"]
                .iter().any(|p| err_text.contains(p));
            if is_server_cmd && is_incompatible {
                if let Some(archive_dir) = archive_incompatible_dir {
                    fs::create_dir_all(&archive_dir)
                        .map_err(|e| format!("failed to create archive directory '{}': {e}", archive_dir.display()))?;
                    let base_name = db_path.file_name().and_then(|n| n.to_str()).unwrap_or("nola.db");
                    for suffix in ["", "-wal", "-shm"] {
                        let src = if suffix.is_empty() { db_path.clone() } else { PathBuf::from(format!("{}{}", db_path.display(), suffix)) };
                        if src.exists() {
                            let dst = archive_dir.join(format!("{base_name}{suffix}"));
                            fs::rename(&src, &dst)
                                .or_else(|_| fs::copy(&src, &dst).and_then(|_| fs::remove_file(&src)))
                                .map_err(|e| format!("failed to archive incompatible store '{}' to '{}': {e}", src.display(), dst.display()))?;
                        }
                    }
                    Store::open(&db_path).map_err(|e| format!("failed to open fresh store after archive: {e}"))?
                } else {
                    eprintln!("{}", json!({
                        "type": "nola.service.startup_failure", "protocol_version": 1,
                        "code": "incompatible_canonical_store", "detail": err_text
                    }));
                    return Ok(1);
                }
            } else {
                return Err(format!("failed to open store: {first_err}"));
            }
        }
    };
    bind_store_vault_path(&store, &default_vault_path(&db_path))?;
    if let Err(e) = crate::conversation_model::settle(&store) { eprintln!("[Nola] conversation models were not converted yet: {e}"); }
    if let Err((code, e)) = crate::model_control::profiles::move_parameters_to_catalog(&store).and_then(|()| crate::model_control::profiles::share_declarations(&store)) { eprintln!("[Nola] model settings were not moved yet: {code}: {e}"); }
    let home = Some(default_home_dir());
    let suite = Arc::new(ModulesSuite::new(store.clone(), workspace.clone(), home.clone()));

    let command = opts.positional.first().map(String::as_str);
    if !command.is_some_and(|name| help::exists(name)) || matches!(command, Some("run" | "review" | "tui" | "mcp-serve" | "agent" | "room" | "orch")) {
        crate::orchestrator::keeper::this_program_ends_early();
    }
    if let Some(cmd) = command {
        let rest = &opts.positional[1..];
        return match cmd {
            "config" => handle_config_cmd(&store, &workspace, rest, opts.lang.as_deref()),
            "sessions" => handle_sessions_cmd(&store, &suite, rest, opts.json_mode),
            "web" => crate::web_server::run_web_server(store, suite, rest, opts.json_mode),
            "tui" => {
                if !rest.is_empty() {
                    return Err(format!("unknown tui argument '{}'. Run 'nola tui --help' for usage.", rest[0]));
                }
                crate::tui::run_tui(store, suite, &workspace, tui_launch_opts(&db_path, &opts))
            }
            "model" => handle_model_cmd(&store, &workspace, rest, TuiLocale::from_env_or_override(opts.lang.as_deref(), None)),
            "channel" => channel_cmd::handle_channel_cmd(&store, &suite, &db_path, &workspace, rest),
            "model-import-bridge" => handle_model_import_bridge_cmd(&store, &suite, rest),
            "model-siwc-bridge" => handle_model_siwc_bridge_cmd(&store, &db_path, rest),
            "memory" => handle_memory_cmd(&store, rest, opts.lang.as_deref()),
            "relay" => relay_cmd::handle_relay_cmd(&store, rest, opts.json_mode),
            "verify" => verify_cmd::handle_verify_cmd(&store, rest, opts.json_mode),
            "agent" | "room" | "orch" => {
                agent_cmd::handle_agent_cmd(&store, &suite, &workspace, cmd, rest, opts.json_mode)
            }
            "mcp" => {
                // Everything after `--` is the command of the server.
                let split = opts.double_dash_pos.map_or(rest.len(), |at| at.saturating_sub(1).min(rest.len()));
                project_cmd::handle_mcp_cmd(&store, &suite, &workspace, &rest[..split], opts.double_dash_pos.map(|_| &rest[split..]))
            }
            "doctor" => project_cmd::handle_doctor_cmd(&store, &db_path, &workspace),
            "review" => {
                let locale = TuiLocale::from_env_or_override(opts.lang.as_deref(), None);
                let Some(prompt) = project_cmd::review_request(&workspace, rest, locale)? else {
                    println!("{}", output::say("No changes."));
                    return Ok(0);
                };
                // Reviews change nothing. A person who picks a permission mode can let one run tests.
                let mut opts = opts;
                opts.read_only = resolve_explicit_cli_profile(&opts).is_none();
                execute_agent_turn(&store, &suite, &db_path, &workspace, &home, &opts, &prompt, None)
            }
            "mcp-serve" => mcp_serve_cmd::handle_mcp_serve_cmd(&suite, &workspace, rest),
            "plugin" => handle_plugin_cmd(&store, &suite, &db_path, rest),
            "scheduler" => handle_scheduler_cmd(&store, &suite, &opts, rest),
            "run" => {
                // A mistyped option must not become part of the task.
                let typed = opts.double_dash_pos.map_or(rest.len(), |at| at.saturating_sub(1).min(rest.len()));
                match rest[..typed].iter().find(|word| looks_like_option(word)) {
                    Some(flag) => Err(format!("unknown option '{flag}'. Run 'nola help run' for usage, or write -- before the task to send it as it is.")),
                    None => handle_run_subcommand(&store, &suite, &db_path, &workspace, &home, &opts, rest),
                }
            }
            "server" => {
                let wants_uds = rest.iter().any(|a| {
                    a == "--socket" || a.starts_with("--socket=")
                        || a == "--parent-pid" || a.starts_with("--parent-pid=")
                });
                if wants_uds { crate::daemon::run_daemon(store, suite, &db_path, rest) }
                else { crate::web_server::run_web_server(store, suite, rest, opts.json_mode) }
            }
            "daemon" => {
                let wants_http = rest.iter().any(|a| a == "--host" || a == "--port" || a.starts_with("--host=") || a.starts_with("--port="));
                if wants_http { crate::web_server::run_web_server(store, suite, rest, opts.json_mode) }
                else { crate::daemon::run_daemon(store, suite, &db_path, rest) }
            }
            other if other.starts_with("--") && opts.double_dash_pos != Some(0) => {
                Err(format!("unknown option '{other}'. Run 'nola --help' for usage."))
            }
            other => Err(help::unknown(other, TuiLocale::from_env_or_override(opts.lang.as_deref(), None))),
        };
    }

    let locale = TuiLocale::from_env_or_override(opts.lang.as_deref(), None);
    if opts.prompt.is_some() {
        return Err(locale.pick([
            "Top-level `--prompt/-p` is not supported. Run a one-shot task with: nola run \"<task>\" (or run `nola` for interactive TUI).",
            "顶层命令不支持 `--prompt/-p`。执行单次任务请运行：nola run \"<任务>\"（或直接运行 `nola` 进入交互式终端）。",
            "頂層命令不支援 `--prompt/-p`。執行單次任務請執行：nola run \"<任務>\"（或直接執行 `nola` 進入互動式終端）。",
            "トップレベルでは `--prompt/-p` を使えません。単発タスクは `nola run \"<タスク>\"`（対話画面は `nola`）を実行してください。",
            "최상위 명령에서는 `--prompt/-p`를 지원하지 않습니다. 단일 작업은 `nola run \"<작업>\"` (대화형 TUI는 `nola`)을 실행하세요.",
            "`--prompt/-p` wird auf oberster Ebene nicht unterstützt. Für Einzelaufgaben: nola run \"<Aufgabe>\" (oder `nola` für TUI).",
            "`--prompt/-p` no se admite en el nivel raíz. Para una tarea única ejecuta: nola run \"<tarea>\" (o `nola` para la TUI).",
            "`--prompt/-p` n’est pas pris en charge à la racine. Pour une tâche unique : nola run \"<tâche>\" (ou `nola` pour le terminal).",
            "`--prompt/-p` не поддерживается на верхнем уровне. Для разовой задачи запустите: nola run \"<задача>\" (или `nola` для TUI).", "A opção `--prompt/-p` no nível principal não é suportada. Execute uma tarefa única com: nola run \"<task>\" (ou execute `nola` para a TUI interativa).", "الخيار `--prompt/-p` في المستوى الأعلى غير مدعوم. شغّل مهمة لمرة واحدة عبر: nola run \"<task>\" (أو شغّل `nola` لواجهة TUI التفاعلية).", "L'opzione `--prompt/-p` di primo livello non è supportata. Esegui un'attività singola con: nola run \"<task>\" (oppure esegui `nola` per la TUI interattiva).", "टॉप-लेवल `--prompt/-p` समर्थित नहीं है। इसके साथ एक बार का कार्य चलाएं: nola run \"<task>\" (या इंटरैक्टिव TUI के लिए `nola` चलाएं)।", "`--prompt/-p` tingkat atas tidak didukung. Jalankan tugas sekali jalan dengan: nola run \"<task>\" (atau jalankan `nola` untuk TUI interaktif).",
        ]).into());
    }
    if io::stdin().is_terminal() && !opts.json_mode {
        return crate::tui::run_tui(store, suite, &workspace, tui_launch_opts(&db_path, &opts));
    }
    Err(locale.pick([
        "Interactive terminal required for `nola`. For piped/non-TTY tasks run `echo \"<task>\" | nola run`, or start the Web UI with `nola web`.",
        "直接运行 `nola` 需要交互式终端（TTY）。管道或脚本任务请使用 `echo \"<任务>\" | nola run`，或运行 `nola web` 启动网页端。",
        "直接執行 `nola` 需要互動式終端（TTY）。管線或指令碼任務請使用 `echo \"<任務>\" | nola run`，或執行 `nola web` 啟動網頁端。",
        "`nola` には対話型ターミナル（TTY）が必要です。パイプ実行は `echo \"<タスク>\" | nola run`、Web 画面は `nola web` を使ってください。",
        "`nola` 실행에는 대화형 터미널(TTY)이 필요합니다. 파이프 작업은 `echo \"<작업>\" | nola run`, 웹 UI는 `nola web`을 사용하세요.",
        "Für `nola` ist ein interaktives Terminal erforderlich. Für Pipes: `echo \"<Aufgabe>\" | nola run`, für Web-UI: `nola web`.",
        "`nola` requiere una terminal interactiva. Para tuberías usa `echo \"<tarea>\" | nola run`, o inicia la interfaz web con `nola web`.",
        "`nola` nécessite un terminal interactif. En mode tube utilisez `echo \"<tâche>\" | nola run`, ou lancez `nola web`.",
        "Для `nola` требуется интерактивный терминал. Для конвейера используйте `echo \"<задача>\" | nola run`, для веб-интерфейса — `nola web`.", "Terminal interativo necessário para `nola`. Para tarefas em pipe/non-TTY execute `echo \"<task>\" | nola run`, ou inicie a Web UI com `nola web`.", "يتطلب `nola` طرفية تفاعلية. للمهام الممررة أو غير الطرفية (non-TTY) شغّل `echo \"<task>\" | nola run`، أو ابدأ واجهة الويب باستخدام `nola web`.", "Terminale interattivo richiesto per `nola`. Per attività in pipe/non-TTY esegui `echo \"<task>\" | nola run`, oppure avvia la Web UI con `nola web`.", "`nola` के लिए इंटरैक्टिव टर्मिनल आवश्यक है। पाइप किए गए/non-TTY कार्यों के लिए `echo \"<task>\" | nola run` चलाएँ, या `nola web` से Web UI शुरू करें।", "Terminal interaktif diperlukan untuk `nola`. Untuk tugas piped/non-TTY jalankan `echo \"<task>\" | nola run`, atau mulai Web UI dengan `nola web`.",
    ]).into())
}

fn resolve_explicit_cli_profile(opts: &CliOptions) -> Option<PermissionProfile> {
    opts.permission_profile
        .or_else(|| opts.profile.as_deref().and_then(|s| PermissionProfile::parse_strict(s).ok()))
        .or_else(|| std::env::var("NOLA_PERMISSION_PROFILE").ok().and_then(|s| PermissionProfile::parse_strict(&s).ok()))
        .or_else(|| opts.yes.then_some(PermissionProfile::AllowAll))
}

fn resolve_profile(opts: &CliOptions) -> PermissionProfile {
    resolve_explicit_cli_profile(opts).unwrap_or(PermissionProfile::WorkspaceAuto)
}

fn resolve_network_allowed(opts: &CliOptions, cfg: &AppliedConfig) -> bool {
    !opts.network_policy.as_deref().or(cfg.network_policy.as_deref()).unwrap_or("allow").eq_ignore_ascii_case("deny")
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let (mut opts, mut i, mut end_of_options) = (CliOptions::default(), 0, false);
    let next_arg = |i: &mut usize, msg: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| msg.to_string())
    };
    while i < args.len() {
        let a = args[i].as_str();
        if end_of_options { opts.positional.push(a.to_string()); i += 1; continue; }
        if opts.positional.is_empty() && !a.starts_with('-') {
            for word in help::expand(a) {
                if word == "--resume" { opts.resume = true; } else { opts.positional.push(word.to_owned()); }
            }
            i += 1;
            continue;
        }
        let own_options = opts.positional.first().is_some_and(|name| help::has_own_options(name));
        let prev_takes_subcmd_value = opts.positional.last().is_some_and(|p| {
            SHARED_VALUE_FLAGS.contains(&p.as_str())
                || matches!(p.as_str(), "--archive-incompatible-store" | "--title" | "--content" | "--summary" | "--kind" | "--category" | "--scope" | "--tags" | "--tag" | "--config")
        });
        if prev_takes_subcmd_value { opts.positional.push(a.to_string()); i += 1; continue; }
        if a == "--" { end_of_options = true; opts.double_dash_pos = Some(opts.positional.len()); i += 1; continue; }
        if own_options {
            let (flag, inline_val) = a.split_once('=').map_or((a, None), |(f, v)| (f, Some(v)));
            match flag {
                "--project" | "-C" => opts.project = Some(PathBuf::from(match inline_val { Some(v) => v.to_string(), None => next_arg(&mut i, "--project requires a directory")? })),
                "--db" | "--database" => opts.db_path = Some(PathBuf::from(match inline_val { Some(v) => v.to_string(), None => next_arg(&mut i, "--db requires a path")? })),
                "--lang" => opts.lang = Some(match inline_val { Some(v) => v.trim().to_string(), None => next_arg(&mut i, "--lang requires a locale")?.trim().to_string() }),
                "--json" if inline_val.is_none() => opts.json_mode = true,
                "--output" | "-o" => opts.output_file = Some(PathBuf::from(match inline_val { Some(v) => v.to_string(), None => next_arg(&mut i, "--output requires a file path")? })),
                "--debug" if inline_val.is_none() => opts.debug = true,
                _ => opts.positional.push(a.to_string()),
            }
            i += 1;
            continue;
        }
        let (flag, inline_val) = if a.starts_with("--") {
            a.split_once('=').map_or((a, None), |(f, v)| (f, Some(v)))
        } else { (a, None) };
        let take_val = |i: &mut usize, msg: &str| -> Result<String, String> {
            match inline_val {
                Some(v) => Ok(v.to_string()),
                None => next_arg(i, msg),
            }
        };
        match flag {
            "--project" | "-C" => opts.project = Some(PathBuf::from(take_val(&mut i, "--project requires a directory")?)),
            "--config" => opts.config_file = Some(PathBuf::from(take_val(&mut i, "--config requires a file path")?)),
            "--atif-trajectory" => opts.atif_trajectory = Some(PathBuf::from(take_val(&mut i, "--atif-trajectory requires a file path")?)),
            "--db" | "--database" => opts.db_path = Some(PathBuf::from(take_val(&mut i, "--db requires a path")?)),
            "--json" if inline_val.is_none() => opts.json_mode = true,
            "--output-format" => {
                let fmt = take_val(&mut i, "--output-format requires a value")?;
                opts.json_mode = fmt == "json" || fmt == "stream-json";
            }
            "--json-schema" => opts.json_schema = Some(take_val(&mut i, "--json-schema requires JSON or file path")?),
            "--lang" => opts.lang = Some(take_val(&mut i, "--lang requires a locale")?.trim().to_string()),
            "--profile" => {
                let raw = take_val(&mut i, "--profile requires a profile name")?.trim().to_string();
                if raw.eq_ignore_ascii_case("accept_edits") || raw.eq_ignore_ascii_case("accept-edits") {
                    return Err(PermissionProfile::parse_strict(&raw).unwrap_err());
                }
                opts.profile = Some(raw);
            }
            "--yes" | "-y" if inline_val.is_none() => opts.yes = true,
            "--permission-profile" => {
                let raw = take_val(&mut i, "--permission-profile requires a value")?;
                opts.permission_profile = Some(PermissionProfile::parse_strict(&raw)?);
            }
            "--network-policy" => opts.network_policy = Some(take_val(&mut i, "--network-policy requires allow|ask|deny")?),
            "--force-tool-set" => {
                let raw = take_val(&mut i, "--force-tool-set requires auto|all|write")?.to_ascii_lowercase();
                opts.force_tool_set = match raw.as_str() {
                    "auto" => ForceToolSet::Auto, "write" => ForceToolSet::Write, "all" => ForceToolSet::All,
                    other => return Err(format!("invalid --force-tool-set '{other}' (expected auto|write|all)")),
                };
            }
            "--session" => opts.session_id = Some(take_val(&mut i, "--session requires an id")?),
            "--resume" | "-r" if inline_val.is_none() => opts.resume = true,
            "--continue" | "-c" if inline_val.is_none() => { opts.continue_last = true; opts.resume = true; }
            "--reasoning-effort" => opts.reasoning_effort = Some(take_val(&mut i, "--reasoning-effort requires a level (e.g. none|low|medium|high)")?.trim().to_string()),
            "--no-tools" if inline_val.is_none() => opts.no_tools = true,
            "--output" | "-o" => opts.output_file = Some(PathBuf::from(take_val(&mut i, "--output requires a file path")?)),
            "--debug" if inline_val.is_none() => opts.debug = true,
            "--max-steps" | "--max-iterations" => {
                opts.max_steps = Some(take_val(&mut i, "--max-steps requires an integer")?.parse().map_err(|_| "--max-steps must be an integer")?);
            }
            "--prompt" | "-p" => opts.prompt = Some(take_val(&mut i, "--prompt requires text")?),
            "--model" | "-m" => opts.model = Some(take_val(&mut i, "--model requires a model id")?),
            "--backend" | "--execution-backend" => opts.backend = Some(take_val(&mut i, "--backend requires an execution backend id (nola|codex|claude_code|antigravity|opencode)")?.trim().to_string()),
            "--endpoint" => opts.endpoint = Some(take_val(&mut i, "--endpoint requires a URL")?),
            "--host-request-stdin" if inline_val.is_none() => opts.host_request_stdin = true,
            "--allowed-dir" | "--allow-dir" => opts.allowed_dirs.push(PathBuf::from(take_val(&mut i, "--allowed-dir requires a path")?)),
            "--skill-dir" => opts.skill_dirs.push(PathBuf::from(take_val(&mut i, "--skill-dir requires a path")?)),
            "--no-skills" if inline_val.is_none() => opts.no_skills = true,
            "--github-skill" => opts.github_skills.push(take_val(&mut i, "--github-skill requires an id")?),
            _ => opts.positional.push(a.to_string()),
        }
        i += 1;
    }
    Ok(opts)
}

fn default_config_path() -> PathBuf {
    let home_dir = default_home_dir().join(".nola");
    let jsonc = home_dir.join("config.jsonc");
    if jsonc.exists() { return jsonc; }
    let json = home_dir.join("config.json");
    if json.exists() { json } else { jsonc }
}

fn validate_config_file(path: &Path) -> Result<AppliedConfig, String> {
    let raw = read_config_file_safe(path)?;
    let cfg = parse_applied_config_json(&strip_jsonc(&raw))
        .map_err(|e| format!("invalid config JSONC '{}': {e}", path.display()))?;
    let mut conn_ids = BTreeSet::new();
    for conn in &cfg.llm.connections {
        if conn.id.trim().is_empty() { return Err("connection 'id' must not be empty".into()); }
        if !conn_ids.insert(conn.id.clone()) { return Err(format!("duplicate connection id '{}'", conn.id)); }
        let mut model_ids = BTreeSet::new();
        for m in &conn.models {
            if m.id.trim().is_empty() { return Err(format!("empty model id in connection '{}'", conn.id)); }
            if !model_ids.insert(m.id.clone()) { return Err(format!("duplicate model id '{}' in connection '{}'", m.id, conn.id)); }
        }
    }
    let Some(def) = &cfg.llm.default_model else {
        if cfg.llm.connections.is_empty() {
            return Err(format!("no active model configured in '{}' (example template is commented out; run 'nola config' for interactive setup or uncomment a model)", path.display()));
        }
        return Err("missing required 'llm.default_model' selection".into());
    };
    let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == def.connection) else {
        return Err(format!("default_model connection '{}' not found in llm.connections", def.connection));
    };
    if def.model.trim().is_empty() { return Err("default_model.model must not be empty".into()); }
    if !conn.models.is_empty() && !conn.models.iter().any(|m| m.id == def.model) {
        return Err(format!("default_model '{}' not found in connection '{}'", def.model, conn.id));
    }
    Ok(cfg)
}

fn reject_if_symlink(path: &Path) -> Result<(), String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("refusing to operate on symlink '{}'", path.display()));
    }
    Ok(())
}

fn resolve_default_config_path(workspace: &Path) -> PathBuf {
    discover_config_path(workspace).unwrap_or_else(default_config_path)
}

fn redacted_llm_json(cfg: &AppliedConfig) -> Value { redacted_applied_llm_config(cfg) }

fn handle_init_cmd(workspace: &Path, args: &[String]) -> Result<u8, String> {
    let force = args.iter().any(|a| a == "--force");
    let config_dir = workspace.join(".nola");
    let config_path = config_dir.join("config.jsonc");
    reject_if_symlink(&config_dir)?;
    reject_if_symlink(&config_path)?;
    if config_path.exists() && !force {
        println!("{}", json!({
            "ok": true, "created": false, "path": config_path.display().to_string(),
            "message": "configuration already exists (pass --force to overwrite)"
        }));
        return Ok(0);
    }
    fs::create_dir_all(&config_dir).map_err(|e| format!("failed to create '{}': {e}", config_dir.display()))?;
    reject_if_symlink(&config_path)?;
    fs::write(&config_path, EXAMPLE_CONFIG_JSONC).map_err(|e| format!("failed to write '{}': {e}", config_path.display()))?;
    println!("{}", json!({
        "ok": true, "created": true, "commented_template": true, "path": config_path.display().to_string(),
        "message": "created commented config template (example model: gpt-6.2-sol); run 'nola config' for interactive setup or uncomment a connection"
    }));
    Ok(0)
}

struct WizardPreset {
    id: &'static str, label: &'static str, endpoint: &'static str, protocol: &'static str,
    model: &'static str, env_var: &'static str, context_window: usize, max_output_tokens: usize,
}

const WIZARD_PRESETS: [WizardPreset; 4] = [
    WizardPreset { id: "openai", label: "OpenAI (gpt-6.2-sol, responses)", endpoint: "https://api.openai.com/v1", protocol: "responses", model: "gpt-6.2-sol", env_var: "OPENAI_API_KEY", context_window: 1_050_000, max_output_tokens: 128_000 },
    WizardPreset { id: "anthropic", label: "Anthropic (claude-sonnet-4-6)", endpoint: "https://api.anthropic.com/v1", protocol: "anthropic", model: "claude-sonnet-4-6", env_var: "ANTHROPIC_API_KEY", context_window: 200_000, max_output_tokens: 64_000 },
    WizardPreset { id: "gemini", label: "Gemini (gemini-2.5-pro)", endpoint: "https://generativelanguage.googleapis.com/v1beta", protocol: "gemini", model: "gemini-2.5-pro", env_var: "GEMINI_API_KEY", context_window: 1_048_576, max_output_tokens: 65_536 },
    WizardPreset { id: "custom", label: "OpenAI-Compatible / Custom (chat_completions)", endpoint: "https://api.openai.com/v1", protocol: "chat_completions", model: "gpt-6.2-sol", env_var: "OPENAI_API_KEY", context_window: 128_000, max_output_tokens: 16_384 },
];

fn is_env_var_identifier(input: &str) -> bool {
    let b = input.as_bytes();
    !b.is_empty() && (b[0].is_ascii_alphabetic() || b[0] == b'_') && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

fn prompt_wizard_line(reader: &mut dyn BufRead, prompt: &str, default: Option<&str>, locale: TuiLocale) -> Result<String, String> {
    let mut stdout = io::stdout();
    match default {
        Some(def) => write!(stdout, "{prompt} [{def}]: "),
        None => write!(stdout, "{prompt}: "),
    }.map_err(|e| e.to_string())?;
    stdout.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Err(locale.pick([
            "configuration cancelled (EOF)", "已取消配置（EOF）", "已取消設定（EOF）",
            "設定がキャンセルされました（EOF）", "설정이 취소되었습니다 (EOF)", "Konfiguration abgebrochen (EOF)",
            "configuración cancelada (EOF)", "configuration annulée (EOF)", "настройка отменена (EOF)", "configuração cancelada (EOF)", "تم إلغاء الإعداد (EOF)", "configurazione annullata (EOF)", "कॉन्फ़िगरेशन रद्द किया गया (EOF)", "konfigurasi dibatalkan (EOF)",
        ]).into());
    }
    let trimmed = line.trim();
    Ok(if trimmed.is_empty() { default.unwrap_or("").to_string() } else { trimmed.to_string() })
}

#[allow(clippy::too_many_arguments)]
fn render_wizard_config_jsonc(
    conn_id: &str, endpoint: &str, protocol: &str, model_id: &str,
    context_window: usize, max_output_tokens: usize, api_key_env: Option<&str>, stored_in_vault: bool,
) -> String {
    let auth_line = if let Some(env_name) = api_key_env {
        format!("        \"api_key_env\": {},\n", serde_json::to_string(env_name).unwrap_or_else(|_| "\"OPENAI_API_KEY\"".into()))
    } else if stored_in_vault {
        "        // API key is stored securely in Nola's encrypted Vault.\n".to_string()
    } else { String::new() };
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
    println!("\n{}", locale.pick([
        "No model is configured yet. Let's set up your first model:",
        "当前尚未配置模型，下面将引导你完成首个模型配置：",
        "目前尚未設定模型，以下將引導你完成第一個模型設定：",
        "モデルがまだ設定されていません。最初のモデルを設定しましょう：",
        "아직 설정된 모델이 없습니다. 첫 번째 모델을 설정합니다:",
        "Es ist noch kein Modell konfiguriert. Richten wir dein erstes Modell ein:",
        "Aún no hay ningún modelo configurado. Configuremos tu primer modelo:",
        "Aucun modèle n'est encore configuré. Configurons votre premier modèle :",
        "Модель ещё не настроена. Настроим вашу первую модель:", "Nenhum modelo configurado ainda. Vamos configurar seu primeiro modelo:", "لم يتم تكوين أي نموذج بعد. لنقم بإعداد نموذجك الأول:", "Nessun modello ancora configurato. Configuriamo il tuo primo modello:", "अभी तक कोई मॉडल कॉन्फ़िगर नहीं किया गया है। आइए आपका पहला मॉडल सेट करें:", "Belum ada model yang dikonfigurasi. Mari atur model pertama Anda:",
    ]));
    for (idx, preset) in WIZARD_PRESETS.iter().enumerate() {
        let label = if preset.id == "custom" {
            locale.pick([
                "OpenAI-Compatible / Custom (chat_completions)", "OpenAI 兼容 / 自定义 (chat_completions)",
                "OpenAI 相容 / 自訂 (chat_completions)", "OpenAI 互換 / カスタム (chat_completions)",
                "OpenAI 호환 / 사용자 지정 (chat_completions)", "OpenAI-kompatibel / Benutzerdefiniert (chat_completions)",
                "Compatible con OpenAI / Personalizado (chat_completions)", "Compatible OpenAI / Personnalisé (chat_completions)",
                "OpenAI-совместимый / Пользовательский (chat_completions)", "Compatível com OpenAI / Personalizado (chat_completions)", "متوافق مع OpenAI / مخصص (chat_completions)", "Compatibile OpenAI / Personalizzato (chat_completions)", "OpenAI-संगत / कस्टम (chat_completions)", "Kompatibel OpenAI / Kustom (chat_completions)",
            ])
        } else { preset.label };
        println!("  {}. {}", idx + 1, label);
    }

    let choice_raw = prompt_wizard_line(&mut reader, locale.pick([
        "Choose provider (1-4)", "选择服务商 (1-4)", "選擇服務商 (1-4)", "プロバイダーを選択 (1-4)",
        "공급자 선택 (1-4)", "Anbieter wählen (1-4)", "Elige proveedor (1-4)", "Choisissez le fournisseur (1-4)", "Выберите провайдера (1-4)", "Escolha o provedor (1-4)", "اختر المزوّد (1-4)", "Scegli il provider (1-4)", "प्रदाता चुनें (1-4)", "Pilih penyedia (1-4)",
    ]), Some("1"), locale)?;
    let preset = &WIZARD_PRESETS[choice_raw.parse::<usize>().ok().filter(|n| (1..=WIZARD_PRESETS.len()).contains(n)).map_or(0, |n| n - 1)];

    let endpoint = prompt_wizard_line(&mut reader, locale.pick([
        "API Endpoint", "API 接口地址 (Endpoint)", "API 端點位址 (Endpoint)", "API エンドポイント",
        "API 엔드포인트", "API-Endpunkt", "Endpoint de API", "Point de terminaison API", "URL API (Endpoint)", "Endpoint da API", "نقطة نهاية API", "Endpoint API", "API एंडपॉइंट", "Endpoint API",
    ]), Some(preset.endpoint), locale)?;
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        return Err(format!("invalid API endpoint '{endpoint}' (must start with http:// or https://)"));
    }

    let model_id = prompt_wizard_line(&mut reader, locale.pick([
        "Model ID", "模型 ID", "模型 ID", "モデル ID", "모델 ID", "Modell-ID", "ID del modelo", "ID du modèle", "ID модели", "ID do modelo", "معرّف النموذج", "ID modello", "मॉडल ID", "ID Model",
    ]), Some(preset.model), locale)?;
    if model_id.trim().is_empty() { return Err("model id must not be empty".into()); }

    let default_auth = format!("env:{}", preset.env_var);
    let auth_prompt = locale.pick([
        "API Key or env var (prefix with env: or $; hidden on TTY)",
        "API Key 或环境变量（请以 env: 或 $ 开头；终端输入隐藏）",
        "API Key 或環境變數（請以 env: 或 $ 開頭；終端輸入隱藏）",
        "API キーまたは環境変数（env: または $ で開始；入力非表示）",
        "API 키 또는 환경 변수(env: 또는 $ 접두사 사용; 입력 숨김)",
        "API-Schlüssel oder Umgebungsvariable (mit env: oder $; Eingabe verdeckt)",
        "Clave API o variable de entorno (con prefijo env: o $; entrada oculta)",
        "Clé API ou variable d'environnement (préfixe env: ou $; saisie masquée)",
        "API-ключ или переменная окружения (с префиксом env: или $; ввод скрыт)", "Chave da API ou variável de ambiente (prefixe com env: ou $; oculta no TTY)", "مفتاح API أو متغيّر بيئة (ابدأ بـ env: أو $؛ مخفي في TTY)", "Chiave API o variabile d'ambiente (prefisso env: o $; nascosta su TTY)", "API कुंजी या env वैरिएबल (env: या $ उपसर्ग लगाएँ; TTY पर छिपा हुआ)", "Kunci API atau variabel env (awali dengan env: atau $; tersembunyi di TTY)",
    ]);
    let auth_input = if io::stdin().is_terminal() {
        let prompt_str = format!("{auth_prompt} [{default_auth}]: ");
        let raw = rpassword::prompt_password(&prompt_str).map_err(|e| e.to_string())?;
        let trimmed = raw.trim();
        if trimmed.is_empty() { default_auth.clone() } else { trimmed.to_string() }
    } else {
        prompt_wizard_line(&mut reader, auth_prompt, Some(&default_auth), locale)?
    };

    let (api_key_env, api_key) = if let Some(raw_var) = auth_input.strip_prefix("env:").or_else(|| auth_input.strip_prefix('$')) {
        let var = raw_var.trim();
        if var.is_empty() || !is_env_var_identifier(var) {
            return Err(format!("invalid environment variable name '{}'", auth_input.trim()));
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
        id: preset.id.to_string(), endpoint: endpoint.clone(),
        protocol: Some(preset.protocol.to_string()), provider: Some(preset.id.to_string()),
        api_key: api_key.clone(), api_key_env: api_key_env.clone(), headers: Default::default(),
        models: vec![ModelEntry { id: model_id.clone(), context_window: Some(preset.context_window), max_output_tokens: Some(preset.max_output_tokens), ..Default::default() }],
    });
    applied.llm.default_model = Some(DefaultModelSelection { connection: preset.id.to_string(), model: model_id.clone() });
    save_applied_config(store, &applied)?;

    let config_path = default_config_path();
    reject_if_symlink(&config_path)?;
    if let Some(parent) = config_path.parent() {
        reject_if_symlink(parent)?;
        fs::create_dir_all(parent).map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    let fresh_jsonc = || render_wizard_config_jsonc(
        preset.id, &endpoint, preset.protocol, &model_id,
        preset.context_window, preset.max_output_tokens, api_key_env.as_deref(), api_key.is_some(),
    );
    let jsonc = if config_path.exists() {
        let existing_raw = fs::read_to_string(&config_path).map_err(|e| format!("failed to read '{}': {e}", config_path.display()))?;
        if existing_raw.trim().is_empty() {
            fresh_jsonc()
        } else {
            let mut root: Value = serde_json::from_str(&strip_jsonc(&existing_raw))
                .map_err(|e| format!("failed to parse existing '{}' while merging wizard config: {e}", config_path.display()))?;
            let root_obj = root.as_object_mut().ok_or_else(|| format!("existing '{}' must be a JSON object", config_path.display()))?;
            let llm_entry = root_obj.entry("llm".to_string()).or_insert_with(|| json!({}));
            if !llm_entry.is_object() { *llm_entry = json!({}); }
            let llm_obj = llm_entry.as_object_mut().expect("llm object");
            llm_obj.insert("default_model".into(), json!({ "connection": preset.id, "model": model_id }));
            let conns_entry = llm_obj.entry("connections".to_string()).or_insert_with(|| json!([]));
            if !conns_entry.is_array() { *conns_entry = json!([]); }
            let conns = conns_entry.as_array_mut().expect("connections array");
            conns.retain(|c| c.get("id").and_then(Value::as_str) != Some(preset.id));
            let mut new_conn = json!({
                "id": preset.id, "endpoint": endpoint, "protocol": preset.protocol,
                "models": [{ "id": model_id, "context_window": preset.context_window, "max_output_tokens": preset.max_output_tokens }],
            });
            if let Some(env_name) = api_key_env.as_deref() { new_conn["api_key_env"] = json!(env_name); }
            conns.push(new_conn);
            let mut rendered = serde_json::to_string_pretty(&root).map_err(|e| format!("failed to serialize merged config: {e}"))?;
            rendered.push('\n');
            rendered
        }
    } else { fresh_jsonc() };

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
    opts.open(&config_path)
        .and_then(|mut f| f.write_all(jsonc.as_bytes()))
        .map_err(|e| format!("failed to write '{}': {e}", config_path.display()))?;

    println!("\n{} {} ({}/{})", locale.pick([
        "Saved and applied model config:", "已保存并生效模型配置：", "已儲存並套用模型設定：",
        "モデル設定を保存して適用しました：", "모델 설정을 저장하고 적용했습니다:", "Modellkonfiguration gespeichert und angewendet:",
        "Configuración de modelo guardada y aplicada:", "Configuration du modèle enregistrée et appliquée :", "Конфигурация модели сохранена и применена:", "Configuração do modelo salva e aplicada:", "تم حفظ إعدادات النموذج وتطبيقها:", "Configurazione del modello salvata e applicata:", "मॉडल कॉन्फ़िग सहेजा और लागू किया गया:", "Konfigurasi model disimpan dan diterapkan:",
    ]), config_path.display(), preset.id, model_id);
    if let Some(env_name) = &api_key_env {
        if std::env::var(env_name).ok().map_or(true, |v| v.trim().is_empty()) {
            println!("{} export {env_name}=\"<your-api-key>\"", locale.pick([
                "Hint: export your key before chatting:", "提示：对话前请先设置环境变量：", "提示：對話前請先設定環境變數：",
                "ヒント：会話前に環境変数を設定してください：", "팁: 대화 전에 환경 변수를 설정하세요:",
                "Hinweis: API-Schlüssel vor dem Chat exportieren:", "Sugerencia: exporta tu clave antes de chatear:",
                "Astuce : exportez votre clé avant de discuter :", "Подсказка: задайте переменную окружения перед началом чата:", "Dica: exporte sua chave antes de conversar:", "تلميح: صدّر مفتاحك قبل بدء الدردشة:", "Suggerimento: esporta la tua chiave prima di chattare:", "संकेत: चैट शुरू करने से पहले अपनी कुंजी एक्सपोर्ट करें:", "Petunjuk: ekspor kunci Anda sebelum mulai chat:",
            ]));
        }
    }
    Ok(0)
}

fn handle_config_cmd(store: &Store, workspace: &Path, args: &[String], lang: Option<&str>) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("init") => handle_init_cmd(workspace, &args[1..]),
        Some("example") => { print!("{EXAMPLE_CONFIG_JSONC}"); Ok(0) }
        None => {
            let path = resolve_default_config_path(workspace);
            if path.exists() {
                if let Ok(cfg) = validate_config_file(&path) {
                    output::print_value(&json!({
                        "ok": true, "valid": true, "path": path.display().to_string(),
                        "default_model": cfg.llm.default_model, "connections": cfg.llm.connections.len()
                    }));
                    return Ok(0);
                }
            }
            let active = load_active_config(store);
            if !active.llm.connections.is_empty() && active.llm.default_model.is_some() {
                output::print_value(&json!({
                    "ok": true, "valid": true, "source": "store",
                    "default_model": active.llm.default_model, "connections": active.llm.connections.len()
                }));
                return Ok(0);
            }
            let force_interactive = std::env::var("NOLA_FORCE_INTERACTIVE_CONFIG").ok().is_some_and(|v| !v.trim().is_empty() && v.trim() != "0");
            if io::stdin().is_terminal() || force_interactive {
                return run_interactive_config_wizard(store, TuiLocale::from_env_or_override(lang, None));
            }
            Err(format!("no active model configured (run 'nola config' in an interactive terminal or edit '{}')", path.display()))
        }
        Some("check") => {
            let path = args.get(1).map(PathBuf::from).unwrap_or_else(|| resolve_default_config_path(workspace));
            let cfg = validate_config_file(&path)?;
            output::print_value(&json!({
                "ok": true, "valid": true, "path": path.display().to_string(),
                "default_model": cfg.llm.default_model, "connections": cfg.llm.connections.len()
            }));
            Ok(0)
        }
        Some("apply") => {
            let (mut dry_run, mut explicit_path) = (false, None);
            for a in &args[1..] {
                if a == "--dry-run" { dry_run = true; }
                else if !a.starts_with('-') && explicit_path.is_none() { explicit_path = Some(PathBuf::from(a)); }
            }
            let path = explicit_path.unwrap_or_else(|| resolve_default_config_path(workspace));
            let cfg = validate_config_file(&path)?;
            let route = if dry_run { resolve_model_route(&cfg)? } else { resolve_model_route(&apply_config_file(store, &path)?)? };
            let mut out = json!({
                "ok": true, "applied": !dry_run, "path": path.display().to_string(),
                "connection": route.connection_id, "model": route.model,
                "protocol": route.protocol.as_str(), "endpoint": route.endpoint
            });
            if dry_run { out["dry_run"] = json!(true); }
            output::print_value(&out);
            Ok(0)
        }
        Some("edit") => {
            let path = args.get(1).map(PathBuf::from).unwrap_or_else(|| resolve_default_config_path(workspace));
            reject_if_symlink(&path)?;
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    reject_if_symlink(parent)?;
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                reject_if_symlink(&path)?;
                fs::write(&path, EXAMPLE_CONFIG_JSONC).map_err(|e| e.to_string())?;
            }
            let editor_cmd = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| ["nano", "vi"].iter().find(|bin| find_binary_on_path(bin).is_some()).map(|s| s.to_string()))
                .ok_or_else(|| format!("no editor found (set $VISUAL or $EDITOR, or install nano/vi); config path: {}", path.display()))?;
            let mut parts = editor_cmd.split_whitespace();
            let program = parts.next().ok_or_else(|| "empty $VISUAL/$EDITOR command".to_string())?;
            let status = Command::new(program).args(parts).arg(&path).status()
                .map_err(|e| format!("failed to launch editor '{program}': {e}"))?;
            if !status.success() { return Err(format!("editor '{program}' exited with status {status}")); }
            Ok(0)
        }
        Some(other) => Err(format!("unknown config subcommand '{other}' (expected init|check|apply|example|edit)")),
    }
}

fn print_command_help(cmd: &str, lang: Option<&str>) {
    let locale = TuiLocale::from_env_or_override(lang, None);
    print!("{}", help::command(cmd, locale).unwrap_or_else(|| help::overview(locale)));
    if cmd == "worker" { worker_cmd::print_help(locale); }
}

fn resolve_workspace_root(project_opt: Option<&Path>) -> PathBuf {
    let raw = project_opt.map(Path::to_path_buf)
        .or_else(|| std::env::var_os("NOLA_PROJECT_ROOT").filter(|v| !v.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let candidate = std::path::absolute(&raw).unwrap_or(raw);
    let canonical = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
    if canonical.parent().is_none() || canonical == Path::new("/") {
        let scratch = default_home_dir().join("scratch");
        if fs::create_dir_all(&scratch).is_ok() { return scratch; }
        let fallback = std::env::temp_dir().join("nola-scratch");
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    candidate
}
