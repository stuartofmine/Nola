// SPDX-License-Identifier: AGPL-3.0-only
//! Native Git tool (`status`, `diff`, `log`, `show`, `blame`, `commit`,
//! `worktree_list`, `worktree_create`, `worktree_remove`, `worktree_integrate`).

mod worktrees;
pub use worktrees::{acquire_git_write, registered_worktrees, GitWorktree, GitWriteGuard};

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use nola_types::{
    CapabilityDomain, ContentVersion, ResourceEffect, ResourceOperation, ToolExecutionResult,
    ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};

use crate::file_pipeline::{path_within_workspace, resolve_path};
use crate::process_util::{
    configure_process_group, drain_pipe_bounded, finish_pipe_readers, hide_console_window,
    kill_process_group,
};
use crate::{ToolContext, ToolHandler};

const MAX_BLAME_LINES: usize = 500;
const GIT_TIMEOUT_SECS: u64 = 60;
const MAX_GIT_STDOUT_BYTES: usize = 128 * 1024;
const MAX_GIT_CAPTURE_BYTES: usize = 4 * 1024 * 1024;

fn reject_flag_injection(val: &str, name: &str) -> Result<(), ToolExecutionResult> {
    if val.starts_with('-') {
        return Err(ToolExecutionResult::err_structured(
            "invalid_param",
            format!("'{name}' cannot start with '-'"),
            None,
        ));
    }
    Ok(())
}

fn validate_workspace_path(
    ctx: &ToolContext,
    raw: &str,
    param_name: &str,
) -> Result<(), ToolExecutionResult> {
    reject_flag_injection(raw, param_name)?;
    let resolved = resolve_path(&ctx.workspace_root, raw);
    if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
        && !path_within_workspace(&ctx.workspace_root, &resolved)
    {
        return Err(ToolExecutionResult::err_structured(
            "path_outside_workspace",
            format!("path '{}' escapes workspace root", resolved.display()),
            None,
        ));
    }
    Ok(())
}

fn resolve_worktree_target(
    ctx: &ToolContext,
    args: &Value,
    action: &str,
) -> Result<String, ToolExecutionResult> {
    let Some(path) = args
        .get("worktree_path")
        .or_else(|| args.get("target"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err(ToolExecutionResult::err_structured(
            "missing_param",
            format!("{action} requires 'worktree_path' (or 'target') path"),
            None,
        ));
    };
    reject_flag_injection(path, "target")?;
    let resolved = resolve_path(&ctx.workspace_root, path);
    // Git creates missing parent directories. Check every existing component
    // under the workspace *before* Git can create anything through an alias.
    if let Ok(relative) = resolved.strip_prefix(&ctx.workspace_root) {
        let mut cursor = ctx.workspace_root.clone();
        for part in relative.components() {
            cursor.push(part.as_os_str());
            if part.as_os_str().eq_ignore_ascii_case(".git")
                || std::fs::symlink_metadata(&cursor).is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err(ToolExecutionResult::err_structured(
                    "workspace_escape", "A worktree path cannot traverse a symbolic link or .git", None,
                ));
            }
        }
    }
    if resolved == ctx.workspace_root || (ctx.permission_profile != nola_types::PermissionProfile::AllowAll
        && !path_within_workspace(&ctx.workspace_root, &resolved)
        && !(Path::new(path).is_absolute() && crate::is_safe_temp_worktree_path(Path::new(path))))
    {
        return Err(ToolExecutionResult::err_structured(
            "workspace_escape",
            format!("worktree target '{}' escapes workspace boundary", resolved.display()),
            None,
        ));
    }
    Ok(resolved.to_string_lossy().into_owned())
}

pub struct GitTool;

impl ToolHandler for GitTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "git".into(),
                description: "Git status/diff/log/show/blame/add/commit and worktree management.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "status",
                                "diff",
                                "log",
                                "show",
                                "blame",
                                "add",
                                "stage",
                                "commit",
                                "worktree_list",
                                "worktree_create",
                                "worktree_remove",
                                "worktree_integrate"
                            ]
                        },
                        "message": { "type": "string", "description": "Commit message" },
                        "author": { "type": "string", "description": "Optional 'Name <email>'" },
                        "target": { "type": "string", "description": "Ref (show), file (blame), or worktree path" },
                        "worktree_path": { "type": "string", "description": "Worktree path alias" },
                        "path": { "type": "string", "description": "Path filter or repo dir (status)" },
                        "paths": { "type": "array", "items": { "type": "string" } },
                        "all": { "type": "boolean", "description": "Stage all (-A) for add/stage" },
                        "staged": { "type": "boolean", "description": "Diff --cached" },
                        "stat_only": { "type": "boolean", "description": "Return --stat summary" },
                        "branch": { "type": "string" },
                        "force": { "type": "boolean" },
                        "strategy": { "type": "string", "enum": ["merge", "cherry_pick"] },
                        "start_line": { "type": "integer" },
                        "end_line": { "type": "integer" },
                        "limit": { "type": "integer" }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(action) = args.get("action").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'action'", None);
        };
        let _write = match action {
            "add" | "stage" | "commit" | "worktree_create" | "worktree_remove" | "worktree_integrate" => {
                match acquire_git_write(ctx) {
                    Ok(guard) => Some(guard),
                    Err(err) => return err,
                }
            }
            _ => None,
        };
        let trees = if matches!(action, "worktree_create" | "worktree_remove" | "worktree_integrate") {
            match registered_worktrees(ctx) {
                Ok(trees) => {
                    if let Err(e) = worktrees::require_workspace_tree(ctx, &trees) { return e; }
                    trees
                }
                Err(err) => return err,
            }
        } else {
            Vec::new()
        };
        match action {
            "status" => {
                if let Some(p) = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = reject_flag_injection(p, "path") {
                        return e;
                    }
                    let resolved = resolve_path(&ctx.workspace_root, p);
                    if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                        && !path_within_workspace(&ctx.workspace_root, &resolved)
                    {
                        return ToolExecutionResult::err_structured(
                            "path_outside_workspace",
                            format!("path '{}' escapes workspace root", resolved.display()),
                            None,
                        );
                    }
                    if resolved.is_dir() {
                        let p_str = resolved.to_string_lossy().into_owned();
                        run_git(ctx, &["-C", &p_str, "status", "--short", "--branch"], "git status")
                    } else {
                        run_git(ctx, &["status", "--short", "--branch", "--", p], "git status")
                    }
                } else {
                    run_git(ctx, &["status", "--short", "--branch"], "git status")
                }
            }
            "diff" => {
                let staged = args.get("staged").and_then(|v| v.as_bool()).unwrap_or(false);
                let stat_only = args.get("stat_only").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut cmd_args: Vec<&str> = vec!["diff", "--no-ext-diff", "--no-textconv"];
                if staged {
                    cmd_args.push("--cached");
                }
                if stat_only {
                    cmd_args.push("--stat");
                }
                if let Some(p) = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = validate_workspace_path(ctx, p, "path") {
                        return e;
                    }
                    cmd_args.push("--");
                    cmd_args.push(p);
                }
                run_git(ctx, &cmd_args, "git diff")
            }
            "log" => {
                let n = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .filter(|&n| n > 0)
                    .unwrap_or(10)
                    .clamp(1, 100);
                let n_str = n.to_string();
                let mut cmd_args: Vec<&str> = vec!["log", "--oneline", "-n", &n_str];
                if let Some(p) = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = validate_workspace_path(ctx, p, "path") {
                        return e;
                    }
                    cmd_args.push("--");
                    cmd_args.push(p);
                }
                run_git(ctx, &cmd_args, "git log")
            }
            "show" => {
                let rev = args
                    .get("target")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("HEAD");
                if let Err(e) = reject_flag_injection(rev, "target") {
                    return e;
                }
                let stat_only = args.get("stat_only").and_then(|v| v.as_bool()).unwrap_or(true);
                if stat_only {
                    run_git(ctx, &["show", "--stat", rev, "--"], "git show")
                } else {
                    run_git(ctx, &["show", rev, "--"], "git show")
                }
            }
            "blame" => {
                let Some(path) = args
                    .get("target")
                    .or_else(|| args.get("path"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "blame requires 'target' (or 'path') file path",
                        None,
                    );
                };
                if let Err(e) = validate_workspace_path(ctx, path, "target") {
                    return e;
                }
                let start_line = args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .filter(|&n| n > 0)
                    .map(|n| n as usize)
                    .unwrap_or(1);
                let raw_end = args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .filter(|&n| n > 0)
                    .map(|n| n as usize)
                    .unwrap_or_else(|| start_line.saturating_add(119));
                if raw_end < start_line {
                    return ToolExecutionResult::err_structured(
                        "invalid_param",
                        format!("blame end_line ({raw_end}) must be >= start_line ({start_line})"),
                        None,
                    );
                }
                let end_line = raw_end.min(start_line.saturating_add(MAX_BLAME_LINES - 1));
                let range_arg = format!("{start_line},{end_line}");
                run_git(ctx, &["blame", "-L", &range_arg, "--", path], "git blame")
            }
            "worktree_list" => run_git(ctx, &["worktree", "list", "--porcelain"], "git worktree list"),
            "worktree_create" => {
                let path_s = match resolve_worktree_target(ctx, &args, "worktree_create") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                // When both `worktree_path` and `target` are supplied, treat `target` as start-point ref.
                let start_point = args
                    .get("worktree_path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .and_then(|_| args.get("target").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(sp) = start_point {
                    if let Err(e) = reject_flag_injection(sp, "target") {
                        return e;
                    }
                }
                if let Some(branch) = args
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = reject_flag_injection(branch, "branch") {
                        return e;
                    }
                    let mut cmd = vec!["worktree", "add", "-b", branch, "--", &path_s];
                    if let Some(sp) = start_point {
                        cmd.push(sp);
                    }
                    run_git(ctx, &cmd, "git worktree add")
                } else {
                    let mut cmd = vec!["worktree", "add", "--detach", "--", &path_s];
                    if let Some(sp) = start_point {
                        cmd.push(sp);
                    }
                    run_git(ctx, &cmd, "git worktree add")
                }
            }
            "worktree_remove" => {
                let path_s = match resolve_worktree_target(ctx, &args, "worktree_remove") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                if let Err(e) = worktrees::checked_source(ctx, &trees, Path::new(&path_s), &args, true) { return e; }
                let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
                if force {
                    run_git(ctx, &["worktree", "remove", "--force", "--", &path_s], "git worktree remove")
                } else {
                    run_git(ctx, &["worktree", "remove", "--", &path_s], "git worktree remove")
                }
            }
            "worktree_integrate" => worktrees::integrate(ctx, &args, &trees).unwrap_or_else(|err| err),
            "add" | "stage" => {
                let stage_all = args.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut paths: Vec<String> = Vec::new();
                if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
                    for p in arr.iter().filter_map(|v| v.as_str()) {
                        let trimmed = p.trim();
                        if !trimmed.is_empty() {
                            if let Err(e) = validate_workspace_path(ctx, trimmed, "paths") {
                                return e;
                            }
                            paths.push(trimmed.to_string());
                        }
                    }
                }
                if let Some(p) = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = validate_workspace_path(ctx, p, "path") {
                        return e;
                    }
                    paths.push(p.to_string());
                }
                if !stage_all && paths.is_empty() {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "git add/stage requires 'paths', 'path', or 'all: true'",
                        None,
                    );
                }
                let mut cmd_args: Vec<&str> = vec!["add"];
                if stage_all && paths.is_empty() {
                    cmd_args.extend(["-A", "--", "."]);
                } else {
                    cmd_args.push("--");
                    for p in &paths {
                        cmd_args.push(p.as_str());
                    }
                }
                run_git(ctx, &cmd_args, "git add")
            }
            "commit" => {
                let Some(msg) = args
                    .get("message")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "commit requires non-empty 'message'",
                        None,
                    );
                };
                let author = args
                    .get("author")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(a) = author {
                    if let Err(e) = reject_flag_injection(a, "author") {
                        return e;
                    }
                }
                if let Err(err_res) = verify_git_identity(ctx) {
                    return err_res;
                }
                let before_head = git_head(ctx);
                let mut cmd = git_command(ctx);
                cmd.args(["commit", "-m", msg]);
                if let Some(a) = author {
                    cmd.arg(format!("--author={a}"));
                }
                match run_git_bounded(&mut cmd, ctx.cancel.as_ref(), Duration::from_secs(GIT_TIMEOUT_SECS)) {
                    Ok(o) if o.status.success() => {
                        let after_head = git_head(ctx).unwrap_or_else(|| "HEAD".into());
                        let transition = match before_head {
                            Some(b) => VersionTransition::Modified {
                                before: ContentVersion::GitCommit(b),
                                after: ContentVersion::GitCommit(after_head.clone()),
                            },
                            None => VersionTransition::Created {
                                after: ContentVersion::GitCommit(after_head.clone()),
                            },
                        };
                        let effect = ResourceEffect {
                            uri: ctx.workspace_root.display().to_string(),
                            operation: ResourceOperation::Commit,
                            transition,
                        };
                        ToolExecutionResult::ok_structured(
                            json!({
                                "commit": after_head,
                                "stdout": String::from_utf8_lossy(&o.stdout).trim()
                            }),
                            format!("Created git commit {after_head}"),
                        )
                        .with_effects(vec![effect])
                    }
                    Ok(o) => {
                        let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        let msg = if stderr.is_empty() {
                            String::from_utf8_lossy(&o.stdout).trim().to_string()
                        } else {
                            stderr
                        };
                        ToolExecutionResult::err_structured("git_commit_failed", msg, None)
                    }
                    Err(e) => e.into_tool_result("git commit"),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported git action '{other}'"),
                None,
            ),
        }
    }
}

fn git_command(ctx: &ToolContext) -> Command {
    git_command_in(&ctx.workspace_root)
}

fn git_command_in(dir: &Path) -> Command {
    workspace_command(Path::new("git"), dir)
}

fn workspace_command(bin: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(bin);
    // A Host launched by a Git hook must not inherit the caller's index or worktree.
    for name in [
        "GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_EXTERNAL_DIFF",
        "GIT_NAMESPACE", "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS",
    ] {
        cmd.env_remove(name);
    }
    hide_console_window(&mut cmd);
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "diff.external=",
        "-c",
        "core.pager=cat",
        "-c",
        "color.ui=false",
        "-c",
        "core.quotePath=false",
    ])
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_PAGER", "cat")
    .current_dir(dir);
    cmd
}

fn git_metadata(ctx: &ToolContext, args: &[&str]) -> Option<String> {
    let mut command = git_command(ctx);
    command.args(args);
    let out = run_git_capture(&mut command, None, Duration::from_secs(5), 8193, 1024).ok()?;
    if !out.status.success() || out.stdout.len() > 8192 { return None; }
    let text = String::from_utf8(out.stdout).ok()?;
    let value = text.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn git_config_get(ctx: &ToolContext, key: &str) -> Option<String> {
    git_metadata(ctx, &["config", "--get", key])
}

fn verify_git_identity(ctx: &ToolContext) -> Result<(), ToolExecutionResult> {
    let has_name = std::env::var("GIT_COMMITTER_NAME")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
        || git_config_get(ctx, "user.name").is_some();
    let has_email = std::env::var("GIT_COMMITTER_EMAIL")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
        || git_config_get(ctx, "user.email").is_some();
    if !has_name || !has_email {
        let mut missing = Vec::new();
        if !has_name {
            missing.push("user.name");
        }
        if !has_email {
            missing.push("user.email");
        }
        return Err(ToolExecutionResult::err_structured(
            "git_identity_missing",
            format!(
                "git commit requires configured identity ({}); set via `git config user.name` and `git config user.email`",
                missing.join(", ")
            ),
            Some(json!({"missing_config": missing})),
        ));
    }
    Ok(())
}

fn git_head(ctx: &ToolContext) -> Option<String> {
    git_metadata(ctx, &["rev-parse", "--verify", "HEAD"])
}

struct GitOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

enum GitRunError {
    Cancelled,
    TimedOut(u64),
    Io(String),
}

impl GitRunError {
    fn into_tool_result(self, label: &str) -> ToolExecutionResult {
        match self {
            GitRunError::Cancelled => ToolExecutionResult::err_structured(
                "cancelled",
                format!("{label} cancelled"),
                Some(json!({"cancelled": true, "local_stop": true})),
            ),
            GitRunError::TimedOut(secs) => ToolExecutionResult::err_structured(
                "timeout",
                format!("{label} timed out after {secs}s"),
                Some(json!({"timed_out": true, "local_stop": true})),
            ),
            GitRunError::Io(e) => ToolExecutionResult::err_structured("git_error", e, None),
        }
    }
}

const GIT_KILL_GRACE: Duration = Duration::from_millis(100);

fn run_git_bounded(
    cmd: &mut Command,
    cancel: Option<&Arc<AtomicBool>>,
    timeout: Duration,
) -> Result<GitOutput, GitRunError> {
    run_git_capture(cmd, cancel, timeout, MAX_GIT_CAPTURE_BYTES, MAX_GIT_STDOUT_BYTES)
}

/// Workspace review uses the same process isolation, deadlines and bounded drains as
/// the tool. Drain both pipes to EOF even after the preview budget has been reached.
pub fn workspace_git_output(
    bin: &Path, root: &Path, args: &[&str], timeout: Duration, max_bytes: usize,
) -> Result<(String, bool), String> {
    let stdout = workspace_git_bytes(bin, root, args, &[], timeout, max_bytes)?;
    let truncated = stdout.len() > max_bytes;
    let bytes = &stdout[..stdout.len().min(max_bytes)];
    let bytes = if truncated {
        match std::str::from_utf8(bytes) {
            Err(err) if err.error_len().is_none() => &bytes[..err.valid_up_to()],
            _ => bytes,
        }
    } else {
        bytes
    };
    Ok((String::from_utf8_lossy(bytes).into_owned(), truncated))
}

/// Machine-readable callers need exact bytes and an explicit overflow signal.
/// Retain one byte past the limit so a truncated list can never look complete.
pub fn workspace_git_bytes(
    bin: &Path, root: &Path, args: &[&str], envs: &[(&str, &str)], timeout: Duration, max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut cmd = workspace_command(bin, root);
    cmd.envs(envs.iter().copied());
    cmd.args(["--no-optional-locks", "--no-pager"]).args(args);
    let out = run_git_capture(&mut cmd, None, timeout, max_bytes.saturating_add(1), 16 * 1024)
        .map_err(|e| match e {
            GitRunError::TimedOut(secs) => format!("git timed out after {secs}s"),
            GitRunError::Cancelled => "git cancelled".to_string(),
            GitRunError::Io(e) => e,
        })?;
    if !out.status.success() {
        let message = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if message.is_empty() { format!("git exited with status {}", out.status) } else { message });
    }
    Ok(out.stdout)
}

fn run_git_capture(
    cmd: &mut Command,
    cancel: Option<&Arc<AtomicBool>>,
    timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
) -> Result<GitOutput, GitRunError> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(GitRunError::Cancelled);
    }
    configure_process_group(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| GitRunError::Io(e.to_string()))?;

    let out_buf = Arc::new(Mutex::new(Vec::new()));
    let err_buf = Arc::new(Mutex::new(Vec::new()));
    let t_out = child.stdout.take().map(|mut s| {
        let b = Arc::clone(&out_buf);
        thread::spawn(move || drain_pipe_bounded(&mut s, &b, stdout_limit))
    });
    let t_err = child.stderr.take().map(|mut s| {
        let b = Arc::clone(&err_buf);
        thread::spawn(move || drain_pipe_bounded(&mut s, &b, stderr_limit))
    });

    let deadline = Instant::now() + timeout;
    #[cfg(unix)]
    let status = {
        let mut reaped_status = None;
        loop {
            if crate::process_util::child_exited_without_reap(&child) {
                break;
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                kill_process_group(&mut child, GIT_KILL_GRACE);
                return Err(GitRunError::Cancelled);
            }
            if Instant::now() >= deadline {
                kill_process_group(&mut child, GIT_KILL_GRACE);
                return Err(GitRunError::TimedOut(timeout.as_secs()));
            }
            if let Ok(Some(st)) = child.try_wait() {
                reaped_status = Some(st);
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        finish_pipe_readers(
            &mut child,
            reaped_status.is_some(),
            t_out,
            t_err,
            Instant::now() + Duration::from_millis(250),
            GIT_KILL_GRACE,
            Duration::from_millis(150),
            cancel,
        );
        match reaped_status {
            Some(st) => st,
            None => child
                .try_wait()
                .ok()
                .flatten()
                .or_else(|| child.wait().ok())
                .ok_or_else(|| GitRunError::Io("failed to reap git child".into()))?,
        }
    };
    #[cfg(not(unix))]
    let status = {
        let st = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        kill_process_group(&mut child, GIT_KILL_GRACE);
                        return Err(GitRunError::Cancelled);
                    }
                    if Instant::now() >= deadline {
                        kill_process_group(&mut child, GIT_KILL_GRACE);
                        return Err(GitRunError::TimedOut(timeout.as_secs()));
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    kill_process_group(&mut child, GIT_KILL_GRACE);
                    return Err(GitRunError::Io(e.to_string()));
                }
            }
        };
        finish_pipe_readers(
            &mut child,
            true,
            t_out,
            t_err,
            Instant::now() + Duration::from_millis(250),
            GIT_KILL_GRACE,
            Duration::from_millis(150),
            cancel,
        );
        st
    };

    let stdout = std::mem::take(&mut *out_buf.lock().unwrap());
    let stderr = std::mem::take(&mut *err_buf.lock().unwrap());
    Ok(GitOutput { status, stdout, stderr })
}

fn run_git(ctx: &ToolContext, args: &[&str], label: &str) -> ToolExecutionResult {
    let mut cmd = git_command(ctx);
    cmd.args(args);
    match run_git_bounded(
        &mut cmd,
        ctx.cancel.as_ref(),
        Duration::from_secs(GIT_TIMEOUT_SECS),
    ) {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
            if stdout.len() > MAX_GIT_STDOUT_BYTES {
                let (preview, _, _) =
                    crate::output_store::utf8_byte_slice(&stdout, 0, MAX_GIT_STDOUT_BYTES);
                let mut data = json!({
                    "command": label,
                    "output": preview,
                    "truncated": true,
                    "total_bytes": stdout.len()
                });
                match ctx.output_store.save_scoped(&ctx.session_id, "git", &stdout) {
                    Ok(meta) => {
                        data["full_output_id"] = json!(meta.output_id);
                        data["full_output_available"] = json!(true);
                    }
                    Err(e) => {
                        data["full_output_available"] = json!(false);
                        data["spill_error"] = json!(e);
                    }
                }
                ToolExecutionResult::ok_structured(
                    data,
                    format!("Ran {label} (output {} bytes truncated/spilled)", stdout.len()),
                )
            } else {
                ToolExecutionResult::ok_structured(
                    json!({"command": label, "output": stdout}),
                    format!("Ran {label}"),
                )
            }
        }
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let msg = if stderr.is_empty() {
                String::from_utf8_lossy(&o.stdout).trim().to_string()
            } else {
                stderr
            };
            ToolExecutionResult::err_structured("git_failed", msg, None)
        }
        Err(e) => e.into_tool_result(label),
    }
}
