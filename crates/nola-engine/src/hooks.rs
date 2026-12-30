// SPDX-License-Identifier: AGPL-3.0-only
//! Workspace-trust-gated lifecycle hooks (`PreToolUse`, `PostToolUse`, `SessionStart`, `Stop`).
//! Guarantees clean child process termination on timeout (no detached Mutex deadlock!).

use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use nola_types::{CommandHookConfig, HookDecision, HookEvent};
use serde_json::{json, Value};

const MAX_HOOK_PIPE_BYTES: u64 = 64 * 1024;
const MAX_HOOK_REASON_CHARS: usize = 4 * 1024;

fn truncate_hook_reason(raw: &str) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count <= MAX_HOOK_REASON_CHARS {
        return trimmed.to_string();
    }
    let kept: String = trimmed.chars().take(MAX_HOOK_REASON_CHARS).collect();
    format!("{kept}... [truncated {} chars]", count - MAX_HOOK_REASON_CHARS)
}

#[derive(Debug, Default, Clone)]
pub struct HookRunner {
    hooks: Vec<CommandHookConfig>,
    workspace_root: PathBuf,
}

impl HookRunner {
    /// Load user hooks (`~/.nola/hooks.json`) and, ONLY when `workspace_trusted == true`,
    /// project hooks (`<ws>/.nola/hooks.json`).
    pub fn load(workspace_root: &Path, user_home: Option<&Path>, workspace_trusted: bool) -> Self {
        Self::load_with_options(workspace_root, user_home, workspace_trusted, true, &[])
    }

    /// Load hooks only when `enabled == true`, optionally including enabled plugin hook files.
    pub fn load_with_options(
        workspace_root: &Path,
        user_home: Option<&Path>,
        workspace_trusted: bool,
        enabled: bool,
        extra_hook_files: &[PathBuf],
    ) -> Self {
        if !enabled {
            return Self {
                hooks: Vec::new(),
                workspace_root: workspace_root.to_path_buf(),
            };
        }
        let mut hooks = Vec::new();
        if let Some(home) = user_home {
            hooks.extend(read_hooks_file(&home.join(".nola/hooks.json")));
        }
        if workspace_trusted {
            hooks.extend(read_hooks_file(&workspace_root.join(".nola/hooks.json")));
        }
        for file in extra_hook_files {
            hooks.extend(read_hooks_file(file));
        }
        Self {
            hooks,
            workspace_root: workspace_root.to_path_buf(),
        }
    }

    pub fn hook_count(&self) -> usize {
        self.hooks.len()
    }

    pub fn from_configs(workspace_root: PathBuf, hooks: Vec<CommandHookConfig>) -> Self {
        Self {
            hooks,
            workspace_root,
        }
    }

    pub fn run_event(
        &self,
        event: HookEvent,
        tool_name: &str,
        payload: &Value,
    ) -> Vec<HookDecision> {
        self.run_event_cancellable(event, tool_name, payload, None)
    }

    pub fn run_event_cancellable(
        &self,
        event: HookEvent,
        tool_name: &str,
        payload: &Value,
        cancel: Option<&AtomicBool>,
    ) -> Vec<HookDecision> {
        let mut decisions = Vec::new();
        let mut current_payload = payload.clone();
        for hook in &self.hooks {
            if hook.event != event || !matcher_matches(&hook.matcher, tool_name) {
                continue;
            }
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                decisions.push(HookDecision::Block {
                    reason: "hook cancelled".into(),
                });
                break;
            }
            let input_json = json!({
                "event": event,
                "tool_name": tool_name,
                "workspace_root": self.workspace_root.display().to_string(),
                "payload": current_payload
            });
            let decision = execute_single_hook(hook, &self.workspace_root, &input_json, cancel);
            if let HookDecision::ModifyInput { ref input } = decision {
                current_payload = input.clone();
            }
            let is_block = matches!(decision, HookDecision::Block { .. });
            decisions.push(decision);
            if is_block {
                break;
            }
        }
        decisions
    }
}

pub fn read_hooks_from_file(path: &Path) -> Vec<CommandHookConfig> {
    read_hooks_file(path)
}

/// The list to change and write back. A file that cannot be read is not an empty one.
pub fn user_hooks_for_edit(user_home: &Path) -> Result<Vec<CommandHookConfig>, String> {
    let path = user_home.join(".nola/hooks.json");
    match fs::read_to_string(&path) {
        Ok(raw) if raw.trim().is_empty() => Ok(Vec::new()),
        Ok(raw) => parse_hooks_json(&raw).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn parse_hooks_json(raw: &str) -> Result<Vec<CommandHookConfig>, String> {
    let val: Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid hooks JSON: {e}"))?;
    let hooks: Vec<CommandHookConfig> = if val.is_array() {
        serde_json::from_value(val).map_err(|e| format!("Invalid hook entry: {e}"))?
    } else if let Some(arr) = val.get("hooks").filter(|v| v.is_array()) {
        serde_json::from_value(arr.clone()).map_err(|e| format!("Invalid hook entry: {e}"))?
    } else {
        return Err("Expected a JSON array of hooks or an object with a \"hooks\" array".into());
    };
    normalize_and_validate_hooks(hooks)
}

pub fn normalize_and_validate_hooks(
    hooks: Vec<CommandHookConfig>,
) -> Result<Vec<CommandHookConfig>, String> {
    if hooks.len() > 100 {
        return Err("Too many hooks (maximum 100)".into());
    }
    let mut out = Vec::with_capacity(hooks.len());
    for mut h in hooks {
        h.command = h.command.trim().to_string();
        if h.command.is_empty() {
            return Err("Hook command must not be empty".into());
        }
        h.matcher = h.matcher.trim().to_string();
        if h.matcher.is_empty() {
            h.matcher = "*".to_string();
        }
        h.timeout_ms = h.timeout_ms.clamp(500, 120_000);
        out.push(h);
    }
    Ok(out)
}

pub fn write_user_hooks(
    user_home: &Path,
    hooks: &[CommandHookConfig],
) -> Result<PathBuf, String> {
    let validated = normalize_and_validate_hooks(hooks.to_vec())?;
    let dir = user_home.join(".nola");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    let path = dir.join("hooks.json");
    let tmp = dir.join(format!(".hooks.json.{}.tmp", std::process::id()));
    let content = serde_json::to_string_pretty(&validated)
        .map_err(|e| format!("Failed to serialize hooks: {e}"))?;
    fs::write(&tmp, format!("{content}\n"))
        .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path)
        .map_err(|e| format!("Failed to save {}: {e}", path.display()))?;
    Ok(path)
}

fn read_hooks_file(path: &Path) -> Vec<CommandHookConfig> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_hooks_json(&raw).unwrap_or_default()
}

fn matcher_matches(matcher: &str, tool_name: &str) -> bool {
    let trimmed = matcher.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }
    trimmed
        .split('|')
        .map(str::trim)
        .any(|part| part == "*" || part == tool_name)
}

fn read_capped(mut reader: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = reader.by_ref().take(MAX_HOOK_PIPE_BYTES).read_to_end(&mut buf);
    // Drain any excess bytes so child never stalls on SIGPIPE / full pipe while exiting.
    let mut discard = [0u8; 4096];
    while let Ok(n) = reader.read(&mut discard) {
        if n == 0 {
            break;
        }
    }
    buf
}

#[cfg(unix)]
fn build_hook_command(command: &str, workspace_root: &Path) -> Command {
    let mut cmd = Command::new("/bin/bash");
    cmd.arg("-lc")
        .arg(command)
        .current_dir(workspace_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    cmd
}

#[cfg(windows)]
fn build_hook_command(command: &str, workspace_root: &Path) -> Command {
    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/C")
        .arg(command)
        .current_dir(workspace_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    nola_tools::process_util::configure_process_group(&mut cmd);
    cmd
}

#[cfg(unix)]
fn terminate_hook_child(child: &mut Child) {
    let pgid = child.id() as libc::pid_t;
    unsafe {
        let _ = libc::kill(-pgid, libc::SIGKILL);
    }
    let _ = child.kill();
}

#[cfg(windows)]
fn terminate_hook_child(child: &mut Child) {
    nola_tools::process_util::kill_windows_process_tree(child.id());
    let _ = child.kill();
}

fn execute_single_hook(
    hook: &CommandHookConfig,
    workspace_root: &Path,
    input_json: &Value,
    cancel: Option<&AtomicBool>,
) -> HookDecision {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return HookDecision::Block {
            reason: "hook cancelled".into(),
        };
    }

    let mut cmd = build_hook_command(&hook.command, workspace_root);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return if hook.fail_closed {
                HookDecision::Block {
                    reason: format!("hook failed to spawn (fail_closed): {e}"),
                }
            } else {
                HookDecision::Allow
            };
        }
    };

    // Write stdin and drain stdout/stderr concurrently to avoid pipe deadlocks on large I/O!
    // Use bounded channels rather than unconditional JoinHandle::join() so a detached
    // grandchild holding inherited pipe FDs open can never block timeout/cancel/exit forever.
    let _stdin_handle = child.stdin.take().map(|mut stdin| {
        let bytes = serde_json::to_vec(input_json).unwrap_or_default();
        thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        })
    });
    let stdout_rx = child.stdout.take().map(|out| {
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = tx.send(read_capped(out));
        });
        rx
    });
    let stderr_rx = child.stderr.take().map(|err| {
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = tx.send(read_capped(err));
        });
        rx
    });

    let timeout = Duration::from_millis(hook.timeout_ms.clamp(100, 60_000));
    let deadline = Instant::now() + timeout;
    let status = loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            terminate_hook_child(&mut child);
            let _ = child.wait();
            return HookDecision::Block {
                reason: "hook cancelled".into(),
            };
        }
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_hook_child(&mut child);
                    let _ = child.wait();
                    return if hook.fail_closed {
                        HookDecision::Block {
                            reason: format!("hook timed out after {}ms (fail_closed)", hook.timeout_ms),
                        }
                    } else {
                        HookDecision::Allow
                    };
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break None,
        }
    };

    let drain_grace = Duration::from_millis(250);
    let stdout_bytes = stdout_rx
        .and_then(|rx| rx.recv_timeout(drain_grace).ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_rx
        .and_then(|rx| rx.recv_timeout(drain_grace).ok())
        .unwrap_or_default();

    let Some(status) = status else {
        return if hook.fail_closed {
            HookDecision::Block {
                reason: "hook wait failed (fail_closed)".into(),
            }
        } else {
            HookDecision::Allow
        };
    };

    if !status.success() {
        let stderr = truncate_hook_reason(&String::from_utf8_lossy(&stderr_bytes));
        if hook.fail_closed || status.code() == Some(2) {
            return HookDecision::Block {
                reason: if stderr.is_empty() {
                    format!("hook exited with status {:?}", status.code())
                } else {
                    stderr
                },
            };
        }
        return HookDecision::Allow;
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return HookDecision::Allow;
    }
    match serde_json::from_str::<HookDecision>(trimmed) {
        Ok(HookDecision::Block { reason }) => HookDecision::Block {
            reason: truncate_hook_reason(&reason),
        },
        Ok(decision) => decision,
        Err(e) => {
            if hook.fail_closed {
                HookDecision::Block {
                    reason: format!("hook emitted invalid JSON (fail_closed): {e}"),
                }
            } else {
                HookDecision::Allow
            }
        }
    }
}
