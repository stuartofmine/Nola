// SPDX-License-Identifier: Apache-2.0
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
        let mut hooks = Vec::new();
        if let Some(home) = user_home {
            hooks.extend(read_hooks_file(&home.join(".nola/hooks.json")));
        }
        if workspace_trusted {
            hooks.extend(read_hooks_file(&workspace_root.join(".nola/hooks.json")));
        }
        Self {
            hooks,
            workspace_root: workspace_root.to_path_buf(),
        }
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

fn read_hooks_file(path: &Path) -> Vec<CommandHookConfig> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_runner_respects_cooperative_cancel_immediately() {
        let ws = tempfile::tempdir().unwrap();
        let runner = HookRunner::from_configs(
            ws.path().to_path_buf(),
            vec![CommandHookConfig {
                event: HookEvent::PreToolUse,
                matcher: "*".into(),
                command: "sleep 30".into(),
                timeout_ms: 30_000,
                fail_closed: true,
            }],
        );
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let trigger = std::sync::Arc::clone(&cancel);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            trigger.store(true, Ordering::SeqCst);
        });

        let started = Instant::now();
        let decisions = runner.run_event_cancellable(
            HookEvent::PreToolUse,
            "bash",
            &json!({}),
            Some(&cancel),
        );
        let elapsed = started.elapsed();
        handle.join().unwrap();

        assert_eq!(decisions.len(), 1);
        assert!(matches!(decisions[0], HookDecision::Block { .. }));
        assert!(
            elapsed < Duration::from_secs(2),
            "hook should terminate quickly on cancel, took {elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn hook_runner_timeout_does_not_hang_on_detached_grandchild_holding_pipes() {
        let ws = tempfile::tempdir().unwrap();
        // Spawn a grandchild in a new session (python3 os.setsid) that inherits stdout/stderr
        // and sleeps 5s while the direct hook shell sleeps 30s and times out at 150ms.
        let runner = HookRunner::from_configs(
            ws.path().to_path_buf(),
            vec![CommandHookConfig {
                event: HookEvent::PreToolUse,
                matcher: "*".into(),
                command: "python3 -c 'import os, time; os.setsid(); time.sleep(5)' & sleep 30".into(),
                timeout_ms: 150,
                fail_closed: true,
            }],
        );

        let started = Instant::now();
        let decisions = runner.run_event(HookEvent::PreToolUse, "bash", &json!({}));
        let elapsed = started.elapsed();

        assert_eq!(decisions.len(), 1);
        assert!(matches!(decisions[0], HookDecision::Block { .. }));
        assert!(
            elapsed < Duration::from_secs(2),
            "hook timeout must not hang waiting on detached grandchild pipe FDs, took {elapsed:?}"
        );
    }
}
