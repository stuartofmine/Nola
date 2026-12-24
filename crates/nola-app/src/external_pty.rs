// SPDX-License-Identifier: Apache-2.0
//! Phase 1: External CLI Agent dual-mode engine (Structured Stream <-> Interactive PTY).
//!
//! - Captures a bounded raw stdout/stderr ring buffer for every external CLI turn
//!   (`codex`, `claude_code`, `antigravity`, `opencode`) keyed by `conversation_id`.
//! - Supports one-click interactive PTY takeover backed by `nola_tools::PtyManager`
//!   (POSIX `openpty` + `vt100` screen emulation), automatically resuming the persisted
//!   `external_session_id` when available so users can resolve interactive prompts,
//!   OAuth logins, or stalls and seamlessly return to structured chat.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use nola_store::Store;
use nola_tools::pty::PtyExecTool;
use nola_tools::{PtyManager, ToolContext, ToolHandler};
use nola_types::{now_ms, PermissionProfile, ToolExecutionResult, ToolModelPayload};
use serde_json::{json, Value};

const MAX_RAW_BUFFER_BYTES: usize = 256 * 1024;
const MAX_RETAINED_CONVERSATIONS: usize = 32;

#[derive(Debug, Clone)]
struct ExternalTerminalState {
    conversation_id: String,
    backend: String,
    workspace: String,
    command_preview: String,
    external_session_id: Option<String>,
    pid: Option<u32>,
    mode: String, // "idle" | "structured" | "pty"
    running: bool,
    exit_code: Option<i32>,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    raw_log: String,
    seq: u64,
    pty_session_id: Option<String>,
    cols: u16,
    rows: u16,
}

impl ExternalTerminalState {
    fn new(conversation_id: &str) -> Self {
        Self {
            conversation_id: conversation_id.to_string(),
            backend: String::new(),
            workspace: String::new(),
            command_preview: String::new(),
            external_session_id: None,
            pid: None,
            mode: "idle".to_string(),
            running: false,
            exit_code: None,
            started_at_ms: now_ms(),
            finished_at_ms: None,
            raw_log: String::new(),
            seq: 0,
            pty_session_id: None,
            cols: 120,
            rows: 32,
        }
    }

    fn append_raw(&mut self, prefix: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        if !prefix.is_empty() {
            self.raw_log.push_str(prefix);
        }
        self.raw_log.push_str(text);
        if !text.ends_with('\n') {
            self.raw_log.push('\n');
        }
        if self.raw_log.len() > MAX_RAW_BUFFER_BYTES {
            let cut = self.raw_log.len() - MAX_RAW_BUFFER_BYTES;
            let boundary = self.raw_log.ceil_char_boundary(cut);
            self.raw_log.drain(..boundary);
        }
        self.seq = self.seq.saturating_add(1);
    }
}

fn registry() -> &'static Mutex<BTreeMap<String, ExternalTerminalState>> {
    static REG: OnceLock<Mutex<BTreeMap<String, ExternalTerminalState>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn shared_pty_manager() -> &'static Arc<PtyManager> {
    static PTY: OnceLock<Arc<PtyManager>> = OnceLock::new();
    PTY.get_or_init(|| Arc::new(PtyManager::default()))
}

fn prune_registry_locked(map: &mut BTreeMap<String, ExternalTerminalState>) {
    if map.len() <= MAX_RETAINED_CONVERSATIONS {
        return;
    }
    let mut inactive: Vec<(String, i64)> = map
        .iter()
        .filter(|(_, s)| !s.running && s.pty_session_id.is_none())
        .map(|(k, s)| (k.clone(), s.finished_at_ms.unwrap_or(s.started_at_ms)))
        .collect();
    inactive.sort_by_key(|(_, ts)| *ts);
    for (k, _) in inactive {
        if map.len() <= MAX_RETAINED_CONVERSATIONS {
            break;
        }
        map.remove(&k);
    }
}

pub(crate) fn record_external_turn_start(
    conversation_id: &str,
    backend: &str,
    workspace: &Path,
    command_preview: &str,
    external_session_id: Option<&str>,
    pid: Option<u32>,
) {
    let Ok(mut map) = registry().lock() else { return };
    prune_registry_locked(&mut map);
    let entry = map
        .entry(conversation_id.to_string())
        .or_insert_with(|| ExternalTerminalState::new(conversation_id));
    entry.backend = backend.to_string();
    entry.workspace = workspace.display().to_string();
    entry.command_preview = command_preview.to_string();
    if let Some(sid) = external_session_id.filter(|s| !s.trim().is_empty()) {
        entry.external_session_id = Some(sid.to_string());
    }
    entry.pid = pid;
    entry.mode = "structured".to_string();
    entry.running = true;
    entry.exit_code = None;
    entry.started_at_ms = now_ms();
    entry.finished_at_ms = None;
    entry.append_raw(
        "",
        &format!("\n--- [{backend}] started: {command_preview} ---"),
    );
}

pub(crate) fn record_external_raw_line(conversation_id: &str, stream: &str, line: &str) {
    let Ok(mut map) = registry().lock() else { return };
    let Some(entry) = map.get_mut(conversation_id) else { return };
    let prefix = if stream == "stderr" { "[stderr] " } else { "" };
    entry.append_raw(prefix, line);
}

pub(crate) fn record_external_session_id(conversation_id: &str, sid: &str) {
    if sid.trim().is_empty() {
        return;
    }
    let Ok(mut map) = registry().lock() else { return };
    if let Some(entry) = map.get_mut(conversation_id) {
        entry.external_session_id = Some(sid.to_string());
        entry.seq = entry.seq.saturating_add(1);
    }
}

pub(crate) fn record_external_turn_finish(
    conversation_id: &str,
    exit_code: Option<i32>,
    status: &str,
) {
    let Ok(mut map) = registry().lock() else { return };
    if let Some(entry) = map.get_mut(conversation_id) {
        if entry.mode == "structured" {
            entry.running = false;
        }
        entry.exit_code = exit_code;
        entry.finished_at_ms = Some(now_ms());
        entry.append_raw(
            "",
            &format!(
                "--- [{}] finished ({}, exit={}) ---",
                entry.backend,
                status,
                exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "none".to_string())
            ),
        );
    }
}

fn shell_quote(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    if arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '=' | '@'))
    {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

fn wrap_command_with_runtime_env(
    store: &Store,
    backend: &str,
    cli_command: String,
) -> String {
    crate::execution_backends::hydrate_external_provider_env_policies(store);
    let binding = crate::execution_backends::cached_provider_env_binding(backend);
    let spec = match binding.policy {
        nola_tools::ExecutionEnvironmentPolicy::UserEnvironment => {
            nola_tools::RuntimeEnvironmentSpec::user_environment()
        }
        nola_tools::ExecutionEnvironmentPolicy::IsolatedAgent => {
            nola_tools::RuntimeEnvironmentSpec::isolated_agent(Some(&format!("provider-{backend}")))
        }
        nola_tools::ExecutionEnvironmentPolicy::PluginDedicated => {
            let pid = binding.plugin_id.as_deref().unwrap_or(backend);
            nola_tools::RuntimeEnvironmentSpec::plugin_dedicated(pid, None)
        }
    };
    let Ok(prepared) = nola_tools::RuntimeManager::prepare(&spec) else {
        return cli_command;
    };
    let mut prefix_parts: Vec<String> = Vec::new();
    let removable: Vec<&str> = prepared
        .env_remove
        .iter()
        .map(String::as_str)
        .filter(|k| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    if !removable.is_empty() {
        prefix_parts.push(format!("unset {}", removable.join(" ")));
    }
    for (k, v) in &prepared.env_set {
        if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            prefix_parts.push(format!("export {k}={}", shell_quote(v)));
        }
    }
    if prefix_parts.is_empty() {
        cli_command
    } else {
        format!("{}; exec {cli_command}", prefix_parts.join("; "))
    }
}

fn build_interactive_cli_command(
    backend: &str,
    bin_path: &Path,
    resume_session_id: Option<&str>,
) -> String {
    let bin = shell_quote(&bin_path.to_string_lossy());
    let sid = resume_session_id.map(str::trim).filter(|s| !s.is_empty());
    match backend.trim().to_ascii_lowercase().as_str() {
        "codex" => match sid {
            Some(s) => format!("{bin} resume {}", shell_quote(s)),
            None => bin,
        },
        "claude_code" | "claude" => match sid {
            Some(s) => format!("{bin} --resume {}", shell_quote(s)),
            None => bin,
        },
        "opencode" => match sid {
            Some(s) => format!("{bin} --session {}", shell_quote(s)),
            None => bin,
        },
        _ => bin,
    }
}

fn tool_result_json(res: &ToolExecutionResult) -> Value {
    match &res.payload {
        ToolModelPayload::Structured { model_data, .. } => model_data.clone(),
        ToolModelPayload::Text(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({ "output": s })),
    }
}

fn tool_result_error(res: &ToolExecutionResult) -> String {
    match &res.payload {
        ToolModelPayload::Structured { ui_summary, model_data } => {
            if !ui_summary.trim().is_empty() {
                ui_summary.clone()
            } else {
                model_data.to_string()
            }
        }
        ToolModelPayload::Text(s) => s.clone(),
    }
}

fn pty_tool_context(conversation_id: &str, workspace: &Path) -> ToolContext {
    let mut ctx = ToolContext::new(workspace).with_session_id(conversation_id.to_string());
    ctx.pty = Arc::clone(shared_pty_manager());
    ctx.permission_profile = PermissionProfile::AllowAll;
    ctx
}

/// Start an interactive PTY takeover for an external CLI backend in `conversation_id`.
pub fn takeover_external_pty(
    store: &Store,
    conversation_id: &str,
    backend: &str,
    workspace_override: Option<&Path>,
    cols: u16,
    rows: u16,
) -> Result<Value, (&'static str, String)> {
    let backend_norm = backend.trim().to_ascii_lowercase();
    if !crate::execution_backends::is_external_backend(Some(&backend_norm)) {
        return Err((
            "invalid_params",
            format!("unsupported external backend '{backend}' for PTY takeover"),
        ));
    }
    let bin_path = crate::execution_backends::resolve_backend_binary(&backend_norm).ok_or_else(|| {
        (
            "backend_unavailable",
            format!("external CLI binary for '{backend_norm}' was not found on PATH"),
        )
    })?;

    let workspace = workspace_override
        .map(Path::to_path_buf)
        .or_else(|| {
            store
                .get_session(conversation_id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(s.workspace_root))
                .filter(|p| p.is_dir())
        })
        .or_else(|| {
            registry()
                .lock()
                .ok()
                .and_then(|m| m.get(conversation_id).map(|s| PathBuf::from(&s.workspace)))
                .filter(|p| p.is_dir())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let (persisted_sid, _) =
        crate::execution_backends::load_persisted_external_session_state(store, conversation_id, &backend_norm);
    let resume_sid = persisted_sid.or_else(|| {
        registry()
            .lock()
            .ok()
            .and_then(|m| m.get(conversation_id).and_then(|s| s.external_session_id.clone()))
    });

    // Close any prior interactive PTY for this conversation first.
    let _ = stop_external_pty(conversation_id);

    let raw_command = build_interactive_cli_command(&backend_norm, &bin_path, resume_sid.as_deref());
    let command = wrap_command_with_runtime_env(store, &backend_norm, raw_command);
    let cols = cols.clamp(40, 300);
    let rows = rows.clamp(12, 120);
    let ctx = pty_tool_context(conversation_id, &workspace);
    let tool = PtyExecTool;
    let res = tool.execute(
        &ctx,
        json!({
            "action": "exec",
            "command": command,
            "cwd": ".",
            "cols": cols,
            "rows": rows,
        }),
    );
    if res.is_error {
        return Err(("pty_error", tool_result_error(&res)));
    }
    let data = tool_result_json(&res);
    let pty_id = data["session_id"]
        .as_str()
        .ok_or(("pty_error", "PTY exec did not return session_id".into()))?
        .to_string();

    {
        let Ok(mut map) = registry().lock() else {
            return Err(("internal_error", "external terminal lock poisoned".into()));
        };
        prune_registry_locked(&mut map);
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(|| ExternalTerminalState::new(conversation_id));
        entry.backend = backend_norm;
        entry.workspace = workspace.display().to_string();
        entry.command_preview = command;
        entry.external_session_id = resume_sid;
        entry.mode = "pty".to_string();
        entry.running = true;
        entry.exit_code = None;
        entry.started_at_ms = now_ms();
        entry.finished_at_ms = None;
        entry.pty_session_id = Some(pty_id);
        entry.cols = cols;
        entry.rows = rows;
        entry.seq = entry.seq.saturating_add(1);
    }

    Ok(snapshot_external_terminal(conversation_id))
}

/// Snapshot the current external terminal state (raw structured buffer + live PTY screen/output).
pub fn snapshot_external_terminal(conversation_id: &str) -> Value {
    let (state_opt, pty_id_opt, workspace_path) = {
        let Ok(map) = registry().lock() else {
            return json!({"ok": true, "conversation_id": conversation_id, "mode": "idle", "running": false});
        };
        let s = map.get(conversation_id).cloned();
        let pid = s.as_ref().and_then(|x| x.pty_session_id.clone());
        let ws = s
            .as_ref()
            .map(|x| PathBuf::from(&x.workspace))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("."));
        (s, pid, ws)
    };

    let Some(mut state) = state_opt else {
        return json!({
            "ok": true,
            "conversation_id": conversation_id,
            "mode": "idle",
            "running": false,
            "raw_output": "",
            "screen": "",
            "seq": 0,
        });
    };

    let mut pty_screen = String::new();
    let mut pty_running = state.running;
    let mut pty_exit_code = state.exit_code;

    if let Some(ref pty_id) = pty_id_opt {
        let ctx = pty_tool_context(conversation_id, &workspace_path);
        let tool = PtyExecTool;
        let snap = tool.execute(&ctx, json!({ "action": "screenshot", "session_id": pty_id }));
        if !snap.is_error {
            let v = tool_result_json(&snap);
            if let Some(scr) = v["screen"].as_str() {
                pty_screen = scr.to_string();
            }
            if let Some(r) = v["running"].as_bool() {
                pty_running = r;
            }
            if let Some(ec) = v["exit_code"].as_i64() {
                pty_exit_code = Some(ec as i32);
            }
        }
        let read_res = tool.execute(
            &ctx,
            json!({ "action": "read", "session_id": pty_id, "max_bytes": 65536 }),
        );
        let new_out = if !read_res.is_error {
            tool_result_json(&read_res)["output"].as_str().unwrap_or("").to_string()
        } else {
            String::new()
        };
        if !new_out.is_empty() || state.running != pty_running || state.exit_code != pty_exit_code {
            if let Ok(mut map) = registry().lock() {
                if let Some(e) = map.get_mut(conversation_id) {
                    if !new_out.is_empty() {
                        e.append_raw("", &new_out);
                    }
                    if e.running && !pty_running && e.finished_at_ms.is_none() {
                        e.finished_at_ms = Some(now_ms());
                    }
                    e.running = pty_running;
                    e.exit_code = pty_exit_code;
                    state = e.clone();
                }
            }
        }
    }

    json!({
        "ok": true,
        "conversation_id": state.conversation_id,
        "backend": state.backend,
        "workspace": state.workspace,
        "command_preview": state.command_preview,
        "external_session_id": state.external_session_id,
        "pid": state.pid,
        "mode": state.mode,
        "running": pty_running,
        "exit_code": pty_exit_code,
        "started_at_ms": state.started_at_ms,
        "finished_at_ms": state.finished_at_ms,
        "pty_session_id": state.pty_session_id,
        "cols": state.cols,
        "rows": state.rows,
        "screen": pty_screen,
        "raw_output": state.raw_log,
        "seq": state.seq,
    })
}

pub fn write_external_pty(
    conversation_id: &str,
    input: &str,
) -> Result<Value, (&'static str, String)> {
    let (pty_id, workspace) = {
        let Ok(map) = registry().lock() else {
            return Err(("internal_error", "external terminal lock poisoned".into()));
        };
        let Some(state) = map.get(conversation_id) else {
            return Err(("not_found", "no active external terminal for conversation".into()));
        };
        let Some(pty_id) = state.pty_session_id.clone() else {
            return Err(("invalid_state", "external terminal is not in interactive PTY mode".into()));
        };
        (pty_id, PathBuf::from(&state.workspace))
    };

    let ctx = pty_tool_context(conversation_id, &workspace);
    let res = PtyExecTool.execute(
        &ctx,
        json!({ "action": "write", "session_id": pty_id, "input": input }),
    );
    if res.is_error {
        return Err(("pty_error", tool_result_error(&res)));
    }
    Ok(snapshot_external_terminal(conversation_id))
}

pub fn resize_external_pty(
    conversation_id: &str,
    cols: u16,
    rows: u16,
) -> Result<Value, (&'static str, String)> {
    let cols = cols.clamp(40, 300);
    let rows = rows.clamp(12, 120);
    let (pty_id, workspace) = {
        let Ok(mut map) = registry().lock() else {
            return Err(("internal_error", "external terminal lock poisoned".into()));
        };
        let Some(state) = map.get_mut(conversation_id) else {
            return Err(("not_found", "no active external terminal for conversation".into()));
        };
        state.cols = cols;
        state.rows = rows;
        let Some(pty_id) = state.pty_session_id.clone() else {
            return Ok(snapshot_external_terminal(conversation_id));
        };
        (pty_id, PathBuf::from(&state.workspace))
    };

    let ctx = pty_tool_context(conversation_id, &workspace);
    let res = PtyExecTool.execute(
        &ctx,
        json!({ "action": "resize", "session_id": pty_id, "cols": cols, "rows": rows }),
    );
    if res.is_error {
        return Err(("pty_error", tool_result_error(&res)));
    }
    Ok(snapshot_external_terminal(conversation_id))
}

pub fn stop_external_pty(conversation_id: &str) -> Result<Value, (&'static str, String)> {
    let (pty_id_opt, workspace) = {
        let Ok(mut map) = registry().lock() else {
            return Err(("internal_error", "external terminal lock poisoned".into()));
        };
        let Some(state) = map.get_mut(conversation_id) else {
            return Ok(snapshot_external_terminal(conversation_id));
        };
        let pty_id = state.pty_session_id.take();
        if state.mode == "pty" {
            state.mode = "structured".to_string();
            state.running = false;
            state.finished_at_ms = Some(now_ms());
            state.seq = state.seq.saturating_add(1);
        }
        (pty_id, PathBuf::from(&state.workspace))
    };

    if let Some(pty_id) = pty_id_opt {
        let ctx = pty_tool_context(conversation_id, &workspace);
        let _ = PtyExecTool.execute(&ctx, json!({ "action": "close", "session_id": pty_id }));
    }
    Ok(snapshot_external_terminal(conversation_id))
}
