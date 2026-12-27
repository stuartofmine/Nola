// SPDX-License-Identifier: AGPL-3.0-only
//! Worktree discovery and validation shared by the Git tool and workspace review.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use nola_types::ToolExecutionResult;

use super::{git_command, run_git_capture};
use crate::file_pipeline::canonicalize_clean;
use crate::ToolContext;

const MAX_WORKTREE_BYTES: usize = 256 * 1024;
const MAX_WORKTREES: usize = 1024;

#[derive(Default)]
pub struct GitWorktree {
    pub path: String,
    pub head: String,
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
    pub prunable: bool,
}

impl GitWorktree {
    pub fn is_at(&self, path: &Path) -> bool {
        let recorded = Path::new(&self.path);
        recorded == path || canonicalize_clean(recorded).is_ok_and(|p| p == path)
    }
}

fn invalid_list() -> ToolExecutionResult {
    ToolExecutionResult::err_structured("git_failed", "Cannot read a complete Git worktree list", None)
}

/// A NUL separator preserves literal newlines and spaces. Never use a partial
/// record to decide whether a path can be integrated or removed.
pub fn registered_worktrees(ctx: &ToolContext) -> Result<Vec<GitWorktree>, ToolExecutionResult> {
    let mut cmd = git_command(ctx);
    cmd.args(["--no-optional-locks", "worktree", "list", "--porcelain", "-z"]);
    let output = run_git_capture(&mut cmd, ctx.cancel.as_ref(), Duration::from_secs(5),
        MAX_WORKTREE_BYTES + 1, 8 * 1024)
        .map_err(|e| e.into_tool_result("git worktree list"))?;
    if !output.status.success() {
        return Err(ToolExecutionResult::err_structured(
            "git_failed", String::from_utf8_lossy(&output.stderr).trim(), None,
        ));
    }
    if output.stdout.len() > MAX_WORKTREE_BYTES || !output.stdout.ends_with(b"\0\0") {
        return Err(invalid_list());
    }
    let raw = std::str::from_utf8(&output.stdout).map_err(|_| invalid_list())?;
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for record in raw.split_terminator("\0\0") {
        let mut fields = record.split('\0');
        let path = fields.next().and_then(|s| s.strip_prefix("worktree ")).ok_or_else(invalid_list)?;
        if !Path::new(path).is_absolute() || !seen.insert(path) || items.len() >= MAX_WORKTREES {
            return Err(invalid_list());
        }
        let mut item = GitWorktree { path: path.to_owned(), ..Default::default() };
        for field in fields {
            let (key, value) = field.split_once(' ').unwrap_or((field, ""));
            match key {
                "HEAD" => item.head = value.to_owned(),
                "branch" => item.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_owned()),
                "bare" => item.bare = true,
                "detached" => item.detached = true,
                "locked" => item.locked = true,
                "prunable" => item.prunable = true,
                _ => {}
            }
        }
        items.push(item);
    }
    Ok(items)
}

/// A linked worktree shares refs and the stash stack with the other worktrees.
/// Scope the lock to Git's actual common directory rather than blocking unrelated projects.
static WRITING: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

#[must_use]
pub struct GitWriteGuard(PathBuf);

impl Drop for GitWriteGuard {
    fn drop(&mut self) {
        if let Some(writers) = WRITING.get() {
            writers.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
}

pub fn acquire_git_write(ctx: &ToolContext) -> Result<GitWriteGuard, ToolExecutionResult> {
    let mut cmd = git_command(ctx);
    cmd.args(["rev-parse", "--git-common-dir"]);
    let out = run_git_capture(&mut cmd, ctx.cancel.as_ref(), Duration::from_secs(5), 32769, 2048)
        .map_err(|e| e.into_tool_result("git rev-parse"))?;
    let dir = std::str::from_utf8(&out.stdout).ok()
        .and_then(|text| text.strip_suffix('\n'))
        .filter(|s| out.status.success() && !s.is_empty() && out.stdout.len() <= 32768)
        .and_then(|s| canonicalize_clean(&ctx.workspace_root.join(s)).ok())
        .ok_or_else(|| ToolExecutionResult::err_structured("git_failed", "Cannot locate Git repository", None))?;
    let mut writers = WRITING.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if !writers.insert(dir.clone()) {
        return Err(ToolExecutionResult::err_structured("workspace_busy", "Another Git operation is in progress", None));
    }
    Ok(GitWriteGuard(dir))
}

pub(super) fn require_workspace_tree<'a>(
    ctx: &ToolContext, trees: &'a [GitWorktree],
) -> Result<&'a GitWorktree, ToolExecutionResult> {
    trees.iter().find(|t| !t.bare && t.is_at(&ctx.workspace_root)).ok_or_else(|| {
        ToolExecutionResult::err_structured(
            "workspace_repository_root_required", "Open the root of a Git worktree before changing worktrees", None,
        )
    })
}

pub(super) fn checked_source<'a>(
    ctx: &ToolContext,
    trees: &'a [GitWorktree],
    path: &Path,
    args: &serde_json::Value,
    removing: bool,
) -> Result<&'a GitWorktree, ToolExecutionResult> {
    let target = canonicalize_clean(path).map_err(|_| {
        ToolExecutionResult::err_structured("not_found", "The worktree path is no longer available", None)
    })?;
    let changed = || ToolExecutionResult::err_structured(
        "workspace_head_changed", "The selected worktree changed. Refresh the worktree list", None,
    );
    let (index, item) = trees.iter().enumerate()
        .find(|(_, item)| Path::new(&item.path) == target)
        .ok_or_else(|| if args.get("head").is_some() {
            changed()
        } else {
            ToolExecutionResult::err_structured("invalid_param", "Path is not a worktree of this repository", None)
        })?;
    if item.bare || item.prunable || item.is_at(&ctx.workspace_root) || (removing && index == 0) {
        return Err(ToolExecutionResult::err_structured(
            "invalid_param", "Cannot use the current, main or unavailable worktree as a removal target", None,
        ));
    }
    if item.locked && removing {
        return Err(ToolExecutionResult::err_structured("worktree_locked", "The selected worktree is locked", None));
    }
    if args.get("head").and_then(serde_json::Value::as_str).is_some_and(|head| head != item.head)
        || args.get("branch").and_then(serde_json::Value::as_str)
            .filter(|b| !b.is_empty() && *b != "(detached)")
            .is_some_and(|b| item.branch.as_deref() != Some(b))
    {
        return Err(changed());
    }
    Ok(item)
}

type GitResult<T> = Result<T, ToolExecutionResult>;

fn read_git(
    ctx: &ToolContext, root: &Path, args: &[&str], limit: usize,
) -> GitResult<String> {
    let mut command = super::git_command_in(root);
    command.arg("--no-optional-locks").args(args);
    let result = run_git_capture(&mut command, ctx.cancel.as_ref(), Duration::from_secs(12),
        limit + 1, 4096).map_err(|e| e.into_tool_result("git"))?;
    if !result.status.success() {
        return Err(ToolExecutionResult::err_structured(
            "git_failed", String::from_utf8_lossy(&result.stderr).trim(), None,
        ));
    }
    if result.stdout.len() > limit {
        return Err(ToolExecutionResult::err_structured("git_failed", "Git returned too much data to verify this operation", None));
    }
    String::from_utf8(result.stdout).map_err(|_| ToolExecutionResult::err_structured(
        "git_failed", "Git returned a path that cannot be represented", None,
    ))
}

fn check_clean(ctx: &ToolContext, root: &Path, trees: &[GitWorktree]) -> GitResult<()> {
    let status = read_git(ctx, root, &["status", "--porcelain=v1", "-z", "-uall"], 256 * 1024)?;
    let child_trees: HashSet<_> = trees.iter().filter_map(|tree| {
        Path::new(&tree.path).strip_prefix(root).ok().filter(|rel| !rel.as_os_str().is_empty())
    }).collect();
    for item in status.split_terminator('\0') {
        if let Some(untracked) = item.strip_prefix("?? ") {
            let path = Path::new(untracked);
            if path.starts_with(".nola/checkpoints") || path.starts_with(".nola-staged-attachments")
                || path.ancestors().any(|parent| child_trees.contains(parent))
            {
                continue;
            }
        }
        let code = if root == ctx.workspace_root { "dirty_working_tree" } else { "dirty_worktree" };
        return Err(ToolExecutionResult::err_structured(
            code, "Commit or stash the pending changes before integrating worktrees",
            Some(serde_json::json!({"worktree":root, "dirty_status":crate::output_store::utf8_byte_slice(item, 0, 2048).0})),
        ));
    }
    Ok(())
}

fn in_progress(git_dir: &Path) -> bool {
    ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply", "rebase-merge",
        "sequencer", "index.lock", "MERGE_AUTOSTASH", "BISECT_START"].iter()
        .any(|name| git_dir.join(name).try_exists().unwrap_or(true))
}

fn read_marker(path: &Path) -> Option<String> {
    if std::fs::symlink_metadata(path).ok()?.file_type().is_symlink() { return None; }
    let (_, data) = crate::file_pipeline::read_regular_file_bounded(path, 128).ok()?;
    Some(std::str::from_utf8(&data).ok()?.trim().to_owned())
}

fn abort_own_operation(ctx: &ToolContext, dir: &Path, op: &str, before: &str, source: &str) -> bool {
    let owns_state = if op == "merge" {
        read_marker(&dir.join("MERGE_HEAD")).as_deref() == Some(source)
            && super::git_head(ctx).as_deref() == Some(before)
    } else {
        read_marker(&dir.join("sequencer/head")).as_deref() == Some(before)
            || (read_marker(&dir.join("CHERRY_PICK_HEAD")).as_deref() == Some(source)
                && super::git_head(ctx).as_deref() == Some(before))
    };
    // Never reset an unexpected HEAD or abort a pre-existing merge. Cleanup
    // has its own short deadline, even when the original request was cancelled.
    if owns_state {
        let mut cmd = git_command(ctx);
        cmd.args([op, "--abort"]);
        if !run_git_capture(&mut cmd, None, Duration::from_secs(10), 1024, 2048)
            .is_ok_and(|result| result.status.success()) { return false; }
    }
    !in_progress(dir) && super::git_head(ctx).as_deref() == Some(before)
}

pub(super) fn integrate(
    ctx: &ToolContext, args: &serde_json::Value, trees: &[GitWorktree],
) -> GitResult<ToolExecutionResult> {
    use nola_types::{ContentVersion, ResourceEffect, ResourceOperation, VersionTransition};
    use serde_json::json;
    let root = ctx.workspace_root.as_path();
    let branch = args.get("branch").and_then(|v| v.as_str()).map(str::trim).filter(|b| !b.is_empty());
    let strategy = args.get("strategy").and_then(|v| v.as_str()).unwrap_or("merge");
    let op = match strategy {
        "merge" => "merge",
        "cherry_pick" => "cherry-pick",
        _ => return Err(ToolExecutionResult::err_structured(
            "invalid_param", "Expected a merge or cherry_pick strategy", None,
        )),
    };
    let git_dir_text = read_git(ctx, root, &["rev-parse", "--absolute-git-dir"], 32 * 1024)?;
    let git_dir = Path::new(git_dir_text.strip_suffix('\n').unwrap_or(&git_dir_text));
    if in_progress(git_dir) {
        return Err(ToolExecutionResult::err_structured("workspace_busy", "Finish the current Git operation first", None));
    }
    check_clean(ctx, root, trees)?;
    let (source_ref, source_commit) = if args.get("target").or_else(|| args.get("worktree_path"))
        .and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty())
    {
        let source = super::resolve_worktree_target(ctx, args, "worktree_integrate")?;
        let path = Path::new(&source);
        let tree = checked_source(ctx, trees, path, args, false)?;
        let registered = Path::new(&tree.path);
        check_clean(ctx, registered, trees)?;
        let head = read_git(ctx, registered, &["rev-parse", "--verify", "HEAD"], 128)?;
        if head.trim() != tree.head {
            return Err(ToolExecutionResult::err_structured("workspace_head_changed", "Source worktree changed", None));
        }
        (tree.branch.clone().unwrap_or_else(|| tree.head.clone()), tree.head.clone())
    } else if let Some(branch) = branch {
        super::reject_flag_injection(branch, "branch")?;
        let commit = read_git(ctx, root, &["rev-parse", "--verify", &format!("{branch}^{{commit}}")], 128)?;
        (branch.to_string(), commit.trim().to_owned())
    } else {
        return Err(ToolExecutionResult::err_structured(
            "missing_param", "worktree_integrate requires a worktree path or branch", None,
        ));
    };
    let before = &require_workspace_tree(ctx, trees)?.head;
    let base = read_git(ctx, root, &["merge-base", before, &source_commit], 128)?;
    let base = base.trim();
    if before == &source_commit || base == source_commit {
        return Ok(ToolExecutionResult::ok_structured(
            json!({
                "integrated":false, "already_up_to_date":true, "strategy":strategy,
                "baseline_commit":before, "source_commit":source_commit, "merge_base":base,
            }),
            format!("Branch/worktree '{source_ref}' is already integrated into HEAD"),
        ));
    }
    if strategy == "cherry_pick" || base != before {
        super::verify_git_identity(ctx)?;
    }
    let mut cmd = git_command(ctx);
    if strategy == "cherry_pick" {
        cmd.arg(op).arg(format!("{base}..{source_commit}"));
    } else {
        cmd.args(["-c", "merge.autoStash=false", op, "--no-edit", &source_commit]);
    }
    if in_progress(git_dir) || super::git_head(ctx).as_ref() != Some(before) {
        return Err(ToolExecutionResult::err_structured("workspace_head_changed", "The current worktree changed", None));
    }
    let result = run_git_capture(&mut cmd, ctx.cancel.as_ref(), Duration::from_secs(super::GIT_TIMEOUT_SECS),
        12 * 1024, 4096);
    let output = match result {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        failure => {
            let restored = abort_own_operation(ctx, git_dir, op, before, &source_commit)
                && check_clean(ctx, root, trees).is_ok();
            let failure = match failure {
                Ok(output) => output,
                Err(err) => return Err(err.into_tool_result(op)),
            };
            let message = if restored {
                "Git could not integrate this worktree. The original checkout is intact."
            } else {
                "Git could not integrate this worktree. Check its status before continuing."
            };
            return Err(ToolExecutionResult::err_structured(
                "integration_conflict", message, Some(json!({
                    "rolled_back":restored, "strategy":strategy, "baseline_commit":before,
                    "source_ref":source_ref, "source_commit":source_commit, "merge_base":base,
                    "detail":format!("{}\n{}", String::from_utf8_lossy(&failure.stdout).trim(),
                        String::from_utf8_lossy(&failure.stderr).trim()).trim(),
                })),
            ));
        }
    };
    let after = super::git_head(ctx).ok_or_else(|| {
        ToolExecutionResult::err_structured("git_failed", "Cannot confirm the resulting HEAD", None)
    })?;
    let effect = ResourceEffect {
        uri: root.display().to_string(),
        operation: ResourceOperation::Commit,
        transition: VersionTransition::Modified {
            before: ContentVersion::GitCommit(before.clone()),
            after: ContentVersion::GitCommit(after.clone()),
        },
    };
    Ok(ToolExecutionResult::ok_structured(
        json!({
            "integrated":true, "strategy":strategy, "baseline_commit":before, "source_ref":source_ref,
            "source_commit":source_commit, "merge_base":base, "commit":after, "stdout":output,
        }),
        format!("Integrated '{source_ref}' via {strategy} -> {after}"),
    ).with_effects(vec![effect]))
}
