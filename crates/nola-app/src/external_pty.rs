// SPDX-License-Identifier: AGPL-3.0-only
//! One terminal per store and conversation. A PTY temporarily covers the stream,
//! but never owns the structured turn's lifecycle, session id, or transcript.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use nola_store::Store;
use nola_tools::pty::PtyExecTool;
use nola_tools::{PtyManager, ToolContext, ToolHandler};
use nola_types::{now_ms, PermissionProfile, ToolExecutionResult, ToolModelPayload};
use serde_json::{json, Value};

const MAX_RAW_BUFFER_BYTES: usize = 256 * 1024;
const MAX_RETAINED_CONVERSATIONS: usize = 32;
type TerminalResult = Result<Value, (&'static str, String)>;
type SharedTerminal = Arc<Mutex<Terminal>>;
type Registry = BTreeMap<(u64, String), SharedTerminal>;

#[derive(Default)]
struct Frame {
    backend: String,
    workspace: String,
    command_preview: String,
    external_session_id: Option<String>,
    running: bool,
    exit_code: Option<i32>,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
}

struct Interactive {
    ctx: ToolContext,
    id: String,
    frame: Frame,
    screen: String,
    cols: u16,
    rows: u16,
    turn_at_launch: u64,
}

impl Drop for Interactive {
    fn drop(&mut self) {
        // Each launch has its own owner, so even late cleanup cannot stop a
        // replacement PTY. This also reclaims a session after a natural exit.
        self.ctx.pty.close_for_conversation(&self.ctx.session_id);
    }
}

#[derive(Default)]
struct Terminal {
    stream: Frame,
    pty: Option<Interactive>,
    log: String,
    channel: Option<Channel>,
    turn: u64,
    seq: u64,
    retired: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Channel {
    Output,
    Reasoning,
    Error,
}

impl Terminal {
    fn append(&mut self, text: &str) {
        if text.len() >= MAX_RAW_BUFFER_BYTES {
            self.log.clear();
            self.log.push_str(tail(text));
        } else {
            self.log.push_str(text);
            // Amortize front removal across many token deltas. The visible
            // window is always capped, including between compactions.
            if self.log.len() > MAX_RAW_BUFFER_BYTES + 64 * 1024 {
                let cut = self
                    .log
                    .ceil_char_boundary(self.log.len() - MAX_RAW_BUFFER_BYTES);
                self.log.drain(..cut);
            }
        }
        self.seq = self.seq.saturating_add(1);
    }

    fn newline(&mut self) {
        if !self.log.is_empty() && !self.log.ends_with('\n') {
            self.append("\n");
        }
    }

    fn refresh(&mut self) {
        let Some(pty) = self.pty.as_mut().filter(|p| p.frame.running) else {
            return;
        };
        let result =
            PtyExecTool.execute(&pty.ctx, json!({"action":"screenshot","session_id":pty.id}));
        // A manager may already have pruned an exited session. Retain its
        // last rendered frame, without leaving the input enabled forever.
        let data = if result.is_error {
            Value::Null
        } else {
            tool_result_json(result)
        };
        let running = data["running"].as_bool().unwrap_or(false);
        let screen = data["screen"].as_str().unwrap_or(&pty.screen);
        if !running || screen != pty.screen {
            if screen != pty.screen {
                pty.screen = screen.to_owned();
            }
            if !running {
                pty.frame.running = false;
                pty.frame.exit_code = data["exit_code"].as_i64().map(|n| n as i32);
                pty.frame.finished_at_ms = Some(now_ms());
                if self.turn != pty.turn_at_launch || self.stream.running {
                    self.pty = None;
                }
            }
            self.seq = self.seq.saturating_add(1);
        }
    }

    fn snapshot(&mut self, id: &str) -> Value {
        self.refresh();
        let pty = self.pty.as_ref();
        let frame = pty.map(|p| &p.frame).unwrap_or(&self.stream);
        let mode = if pty.is_some() {
            "pty"
        } else if self.turn > 0 {
            "structured"
        } else {
            "idle"
        };
        json!({
            "ok":true, "conversation_id":id, "mode":mode, "seq":self.seq,
            "backend":frame.backend, "workspace":frame.workspace,
            "command_preview":frame.command_preview, "external_session_id":frame.external_session_id,
            "running":frame.running, "exit_code":frame.exit_code, "pid":null,
            "started_at_ms":frame.started_at_ms, "finished_at_ms":frame.finished_at_ms,
            "pty_session_id":pty.map(|p| &p.id), "cols":pty.map_or(120, |p| p.cols),
            "rows":pty.map_or(32, |p| p.rows), "screen":pty.map_or("", |p| p.screen.as_str()),
            "raw_output":tail(&self.log),
        })
    }
}

fn tail(text: &str) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(MAX_RAW_BUFFER_BYTES))..]
}

fn registry() -> &'static Mutex<Registry> {
    static REG: OnceLock<Mutex<Registry>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(Registry::new()))
}

fn shared_pty_manager() -> &'static Arc<PtyManager> {
    static PTY: OnceLock<Arc<PtyManager>> = OnceLock::new();
    PTY.get_or_init(|| Arc::new(PtyManager::default()))
}

fn scoped_key(store: &Store, id: &str) -> (u64, String) {
    (store.instance_id(), id.to_ascii_lowercase())
}

fn terminal_for(store: &Store, id: &str) -> SharedTerminal {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let entry = Arc::clone(map.entry(scoped_key(store, id)).or_default());
    if map.len() > MAX_RETAINED_CONVERSATIONS {
        // Don't wait for a concurrent takeover or kill a still-live process.
        let mut inactive: Vec<_> = map
            .iter()
            .filter_map(|(key, slot)| {
                if Arc::strong_count(slot) != 1 {
                    return None;
                }
                let state = slot.try_lock().ok()?;
                if state.stream.running
                    || state
                        .pty
                        .as_ref()
                        .is_some_and(|p| p.ctx.pty.is_session_running(&p.id, &p.ctx.session_id))
                {
                    return None;
                }
                let frame = state.pty.as_ref().map_or(&state.stream, |p| &p.frame);
                Some((
                    frame.finished_at_ms.unwrap_or(frame.started_at_ms),
                    key.clone(),
                ))
            })
            .collect();
        inactive.sort_unstable();
        let removed = inactive
            .into_iter()
            .take(map.len() - MAX_RETAINED_CONVERSATIONS)
            .filter_map(|(_, key)| map.remove(&key))
            .collect::<Vec<_>>();
        drop(map);
        drop(removed);
    }
    entry
}

pub(crate) fn close_conversations(store: &Store, ids: &[String]) {
    let removed: Vec<_> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        ids.iter()
            .filter_map(|id| map.remove(&scoped_key(store, id)))
            .collect()
    };
    retire(removed);
}

pub(crate) fn close_store(store: &Store) {
    let removed = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extract_if(.., |(instance, _), _| *instance == store.instance_id())
        .map(|(_, entry)| entry)
        .collect();
    retire(removed);
}

fn retire(removed: Vec<SharedTerminal>) {
    for entry in removed {
        let mut state = entry.lock().unwrap_or_else(|e| e.into_inner());
        state.retired = true;
        let previous = state.pty.take();
        drop(state);
        drop(previous);
    }
}

/// Captures one generation. Late output cannot revive a deleted conversation
/// or finish the following turn. Token deltas never lock the global registry.
pub(crate) struct TurnRecorder {
    entry: SharedTerminal,
    turn: u64,
}

pub(crate) fn record_external_turn_start(
    store: &Store,
    conversation_id: &str,
    backend: &str,
    workspace: &Path,
    command_preview: &str,
    external_session_id: Option<&str>,
) -> TurnRecorder {
    let entry = terminal_for(store, conversation_id);
    let mut state = entry.lock().unwrap_or_else(|e| e.into_inner());
    state.refresh();
    if state.pty.as_ref().is_some_and(|p| !p.frame.running) {
        state.pty = None;
    }
    if state.stream.backend != backend || Path::new(&state.stream.workspace) != workspace {
        state.log.clear();
    }
    state.stream = Frame {
        backend: backend.to_string(),
        workspace: workspace.display().to_string(),
        command_preview: command_preview.to_string(),
        external_session_id: external_session_id
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned),
        running: true,
        started_at_ms: now_ms(),
        ..Frame::default()
    };
    state.turn = state.turn.saturating_add(1);
    let turn = state.turn;
    state.channel = None;
    state.newline();
    state.append(&format!("--- [{backend}] started: {command_preview} ---\n"));
    drop(state);
    TurnRecorder { entry, turn }
}

impl TurnRecorder {
    fn current(&self) -> Option<std::sync::MutexGuard<'_, Terminal>> {
        let state = self.entry.lock().ok()?;
        (!state.retired && state.turn == self.turn && state.stream.running).then_some(state)
    }

    pub(crate) fn delta(&self, channel: Channel, text: &str) {
        if text.is_empty() {
            return;
        }
        let Some(mut state) = self.current() else {
            return;
        };
        if state.channel != Some(channel) || channel == Channel::Error {
            state.newline();
            match channel {
                Channel::Output => (),
                Channel::Reasoning => state.append("[reasoning] "),
                Channel::Error => state.append("[stderr] "),
            }
            state.channel = Some(channel);
        }
        state.append(text);
    }

    pub(crate) fn session(&self, sid: &str) {
        if sid.trim().is_empty() {
            return;
        }
        let Some(mut state) = self.current() else {
            return;
        };
        state.stream.external_session_id = Some(sid.to_owned());
        state.seq = state.seq.saturating_add(1);
    }

    pub(crate) fn finish(&self, code: i32, status: &str) {
        let Some(mut state) = self.current() else {
            return;
        };
        state.stream.running = false;
        state.stream.exit_code = Some(code);
        state.stream.finished_at_ms = Some(now_ms());
        let backend = state.stream.backend.clone();
        state.newline();
        state.append(&format!(
            "--- [{backend}] finished ({status}, exit={code}) ---\n"
        ));
    }
}

impl Drop for TurnRecorder {
    fn drop(&mut self) {
        self.finish(130, "interrupted");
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

fn is_valid_posix_env_key(k: &str) -> bool {
    let mut chars = k.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn write_ephemeral_pty_env_script(
    env_map: &BTreeMap<String, String>,
) -> Result<Option<std::path::PathBuf>, (&'static str, String)> {
    let entries: Vec<(&String, &String)> = env_map
        .iter()
        .filter(|(k, _)| is_valid_posix_env_key(k))
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let env_path = std::env::temp_dir().join(format!("nola-pty-env-{}.sh", nola_types::new_id()));
    let quoted_self = shell_quote(&env_path.to_string_lossy());
    let mut script = format!("rm -f {quoted_self}\n");
    for (k, v) in entries {
        script.push_str(&format!("export {k}={}\n", shell_quote(v)));
    }
    let write_res = {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&env_path)
                .and_then(|mut f| f.write_all(script.as_bytes()))
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&env_path, script)
        }
    };
    if write_res.is_err() {
        let _ = std::fs::remove_file(&env_path);
        return Err((
            "pty_error",
            "failed to stage external runtime environment".to_string(),
        ));
    }
    Ok(Some(env_path))
}

fn wrap_command_with_runtime_env(
    store: &Store,
    backend: &str,
    cli_command: &str,
) -> Result<(String, Option<std::path::PathBuf>), (&'static str, String)> {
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
    let prepared = nola_tools::RuntimeManager::prepare(&spec).map_err(|_| {
        (
            "pty_error",
            "external runtime environment could not be prepared".to_string(),
        )
    })?;
    let mut prefix_parts = vec![String::from("export TERM=xterm-256color")];
    let removable: Vec<&str> = prepared
        .env_remove
        .iter()
        .map(String::as_str)
        .filter(|k| is_valid_posix_env_key(k))
        .collect();
    if !removable.is_empty() {
        prefix_parts.push(format!("unset {}", removable.join(" ")));
    }
    for (k, v) in &prepared.env_set {
        if is_valid_posix_env_key(k) {
            prefix_parts.push(format!("export {k}={}", shell_quote(v)));
        }
    }
    // Stage profile env vars (including Vault secrets) via an ephemeral 0600 self-unlinking script
    // so secret values never appear in `ps aux` or `PtySessionInfo.command`.
    let profile_env = crate::execution_backends::cached_agent_resolved_env(backend);
    let env_script = write_ephemeral_pty_env_script(&profile_env)?;
    if let Some(ref script_path) = env_script {
        prefix_parts.push(format!(". {}", shell_quote(&script_path.to_string_lossy())));
    }
    Ok((
        format!("{}; exec {cli_command}", prefix_parts.join("; ")),
        env_script,
    ))
}

fn dsh_has_tui_profile() -> bool {
    let dsh_home = crate::execution_backends::cached_agent_resolved_env("dsh")
        .get("DSH_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("DSH_HOME").filter(|v| !v.is_empty()).map(std::path::PathBuf::from))
        .or_else(|| nola_tools::RuntimeManager::real_user_home().map(|h| h.join(".dsh")));
    dsh_home.is_some_and(|home| home.join("profiles").join("tui").is_dir())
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
        "opencode" => {
            // A GUI-launched daemon may have no usable background server.
            // Older OpenCode versions have no --standalone flag.
            let private = if crate::execution_backends::opencode_supports_standalone(bin_path) {
                " --standalone"
            } else {
                ""
            };
            match sid {
                Some(s) => format!("{bin}{private} --session {}", shell_quote(s)),
                None => format!("{bin}{private}"),
            }
        }
        "antigravity" | "antigravity_cli" | "antigravity-cli" | "agy" => match sid {
            Some(s) => format!("{bin} --resume {}", shell_quote(s)),
            None => bin,
        },
        "dsh" | "deepseek_harness" => {
            if dsh_has_tui_profile() {
                match sid {
                    Some(s) => format!("{bin} --profile tui --resume {}", shell_quote(s)),
                    None => format!("{bin} --profile tui"),
                }
            } else {
                format!("{bin} --profile web --no-open")
            }
        }
        "cursor_agent" | "cursor-agent" | "cursor_cli" | "cursor-cli" | "cursor" => match sid {
            Some(s) => format!("{bin} --resume {}", shell_quote(s)),
            None => bin,
        },
        "kimi_code" | "kimi-code" | "kimi" | "kimi_cli" | "kimi-cli" => match sid {
            Some(s) => format!("{bin} --session {}", shell_quote(s)),
            None => bin,
        },
        "qwen_code" | "qwen-code" | "qwen" => match sid {
            Some(s) => format!("{bin} --resume {}", shell_quote(s)),
            None => bin,
        },
        "copilot_cli" | "copilot-cli" | "github_copilot" | "copilot" => match sid {
            Some(s) => format!("{bin} --resume {}", shell_quote(s)),
            None => bin,
        },
        "goose" | "goose_cli" | "goose-cli" => match sid {
            Some(s) => format!("{bin} session --resume --session-id {}", shell_quote(s)),
            None => format!("{bin} session"),
        },
        _ => bin,
    }
}

fn tool_result_json(res: ToolExecutionResult) -> Value {
    match res.payload {
        ToolModelPayload::Structured { model_data, .. } => model_data,
        ToolModelPayload::Text(s) => {
            serde_json::from_str(&s).unwrap_or_else(|_| json!({ "output": s }))
        }
    }
}

fn execute(ctx: &ToolContext, args: Value) -> TerminalResult {
    let res = PtyExecTool.execute(ctx, args);
    if res.is_error {
        let message = match res.payload {
            ToolModelPayload::Structured {
                ui_summary,
                model_data,
            } => {
                if ui_summary.trim().is_empty() {
                    model_data.to_string()
                } else {
                    ui_summary
                }
            }
            ToolModelPayload::Text(s) => s,
        };
        return Err(("pty_error", message));
    }
    Ok(tool_result_json(res))
}

fn idle(id: &str) -> Value {
    json!({"ok":true, "conversation_id":id, "mode":"idle", "running":false,
           "screen":"", "raw_output":"", "seq":0})
}

pub(crate) struct TerminalAccess<'a> {
    id: &'a str,
    entry: Option<SharedTerminal>,
}

pub(crate) fn for_store<'a>(store: &Store, id: &'a str) -> TerminalAccess<'a> {
    let key = scoped_key(store, id);
    let entry = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned();
    TerminalAccess { id, entry }
}

impl<'a> TerminalAccess<'a> {
    // Preserve the original single-store Rust entry points. Transport commands
    // always supply the store and never select a terminal by id alone.
    fn unscoped(id: &'a str) -> Self {
        let map = registry().lock().unwrap_or_else(|e| e.into_inner());
        let mut matches = map
            .iter()
            .filter(|((_, key), _)| key.eq_ignore_ascii_case(id));
        let entry = matches
            .next()
            .map(|(_, entry)| entry.clone())
            .filter(|_| matches.next().is_none());
        Self { id, entry }
    }

    fn state(&self) -> Option<std::sync::MutexGuard<'_, Terminal>> {
        let state = self
            .entry
            .as_ref()?
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (!state.retired).then_some(state)
    }

    pub(crate) fn snapshot(&self) -> Value {
        self.state()
            .map_or_else(|| idle(self.id), |mut s| s.snapshot(self.id))
    }

    pub(crate) fn write(&self, input: &str) -> TerminalResult {
        let (ctx, id) = {
            let state = self.state().ok_or((
                "not_found",
                "no active external terminal for conversation".to_string(),
            ))?;
            let pty = state.pty.as_ref().filter(|p| p.frame.running).ok_or((
                "invalid_state",
                "external terminal is not interactive".to_string(),
            ))?;
            (pty.ctx.clone(), pty.id.clone())
        };
        // Never hold an application lock during a potentially blocking write.
        // Closing the terminal can interrupt it, and ids are never reused.
        execute(
            &ctx,
            json!({"action":"write","session_id":id,"input":input,"yield_ms":30}),
        )?;
        self.state()
            .filter(|s| s.pty.as_ref().is_some_and(|p| p.id == id))
            .map(|mut s| s.snapshot(self.id))
            .ok_or((
                "invalid_state",
                "external terminal changed while sending input".to_string(),
            ))
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) -> TerminalResult {
        let Some(mut state) = self.state() else {
            return Ok(idle(self.id));
        };
        let (cols, rows) = (cols.clamp(40, 300), rows.clamp(12, 120));
        if let Some(pty) = state
            .pty
            .as_mut()
            .filter(|p| p.frame.running && (p.cols, p.rows) != (cols, rows))
        {
            execute(
                &pty.ctx,
                json!({"action":"resize","session_id":pty.id,"cols":cols,"rows":rows}),
            )?;
            pty.cols = cols;
            pty.rows = rows;
            state.seq = state.seq.saturating_add(1);
        }
        Ok(state.snapshot(self.id))
    }

    pub(crate) fn stop(&self) -> TerminalResult {
        let Some(mut state) = self.state() else {
            return Ok(idle(self.id));
        };
        let previous = state.pty.take();
        if previous.is_some() {
            state.seq = state.seq.saturating_add(1);
        }
        let snapshot = state.snapshot(self.id);
        drop(state);
        drop(previous);
        Ok(snapshot)
    }
}

pub fn snapshot_external_terminal(conversation_id: &str) -> Value {
    TerminalAccess::unscoped(conversation_id).snapshot()
}

pub fn write_external_pty(conversation_id: &str, input: &str) -> TerminalResult {
    TerminalAccess::unscoped(conversation_id).write(input)
}

pub fn resize_external_pty(conversation_id: &str, cols: u16, rows: u16) -> TerminalResult {
    TerminalAccess::unscoped(conversation_id).resize(cols, rows)
}

pub fn stop_external_pty(conversation_id: &str) -> TerminalResult {
    TerminalAccess::unscoped(conversation_id).stop()
}

/// Start or resume the selected external CLI in the owning conversation.
pub fn takeover_external_pty(
    store: &Store,
    conversation_id: &str,
    backend: &str,
    workspace_override: Option<&Path>,
    cols: u16,
    rows: u16,
) -> TerminalResult {
    let backend = nola_types::ExternalAgentId::parse(backend)
        .ok_or_else(|| {
            (
                "invalid_params",
                format!("unsupported external backend '{backend}' for PTY takeover"),
            )
        })?
        .as_str();
    let entry = terminal_for(store, conversation_id);
    let mut state = entry.lock().unwrap_or_else(|e| e.into_inner());
    let session = crate::runtime_state::get_session_case_insensitive(store, conversation_id)
        .map_err(|e| ("storage_error", e.to_string()))?
        .filter(|_| !state.retired)
        .ok_or(("not_found", "conversation not found".to_string()))?;
    let active_cfg = crate::config::load_active_config(store);
    let resolved_policy = crate::turn_context::resolve_turn_policy(
        store,
        &active_cfg,
        Some(&session.id),
        None,
        None,
    );
    crate::turn_context::ensure_external_agent_allowed(&resolved_policy)
        .map_err(|msg| ("external_agents_denied", msg))?;
    let root = Path::new(&session.workspace_root);
    let workspace = workspace_override
        .unwrap_or(root)
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or((
            "invalid_params",
            "terminal workspace is unavailable".to_string(),
        ))?;
    if workspace_override.is_some()
        && !root.as_os_str().is_empty()
        && !root.canonicalize().is_ok_and(|p| workspace.starts_with(p))
    {
        return Err((
            "invalid_params",
            "terminal workspace is outside the conversation".to_string(),
        ));
    }

    state.refresh();
    if state.pty.as_ref().is_some_and(|p| {
        p.frame.running && p.frame.backend == backend && p.ctx.workspace_root == workspace
    }) {
        return Ok(state.snapshot(conversation_id));
    }
    crate::execution_backends::hydrate_external_provider_env_policies(store);
    let bin_path = crate::execution_backends::resolve_backend_binary(backend).ok_or_else(|| {
        (
            "backend_unavailable",
            format!("external CLI binary for '{backend}' was not found on PATH"),
        )
    })?;
    let resume = match store.agent_session(&session.id, backend).ok().flatten() {
        // A terminal can only continue a conversation at its end.
        Some((known, _)) => known.filter(|s| s.at.is_none()).map(|s| s.id),
        None if state.stream.backend == backend => state.stream.external_session_id.clone(),
        None => None,
    };
    let preview = build_interactive_cli_command(backend, &bin_path, resume.as_deref());
    let (command, env_script) = wrap_command_with_runtime_env(store, backend, &preview)?;
    let (cols, rows) = (cols.clamp(40, 300), rows.clamp(12, 120));
    let mut ctx = ToolContext::new(&workspace).with_session_id(nola_types::new_id());
    ctx.pty = Arc::clone(shared_pty_manager());
    ctx.permission_profile = PermissionProfile::AllowAll;
    let data = match execute(
        &ctx,
        json!({
            "action":"exec", "command":command, "cwd":".", "cols":cols, "rows":rows, "yield_ms":40,
        }),
    ) {
        Ok(d) => d,
        Err(e) => {
            if let Some(path) = env_script {
                let _ = std::fs::remove_file(path);
            }
            return Err(e);
        }
    };
    let Some(id) = data["session_id"].as_str() else {
        if let Some(path) = env_script {
            let _ = std::fs::remove_file(path);
        }
        ctx.pty.close_for_conversation(&ctx.session_id);
        return Err((
            "pty_error",
            "PTY exec did not return session_id".to_string(),
        ));
    };
    // Keep the prior interactive session until the replacement actually starts.
    let turn_at_launch = state.turn;
    let previous = state.pty.replace(Interactive {
        ctx,
        id: id.to_owned(),
        cols,
        rows,
        turn_at_launch,
        screen: String::new(),
        frame: Frame {
            backend: backend.to_owned(),
            workspace: workspace.display().to_string(),
            command_preview: preview,
            external_session_id: resume,
            started_at_ms: now_ms(),
            running: true,
            ..Frame::default()
        },
    });
    state.seq = state.seq.saturating_add(1);
    let snapshot = state.snapshot(conversation_id);
    drop(state);
    drop(previous);
    Ok(snapshot)
}
