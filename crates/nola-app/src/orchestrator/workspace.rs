// SPDX-License-Identifier: AGPL-3.0-only
//! The private copies work items run in: where they start from, what they
//! changed, and how their result reaches the workspace.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use nola_tools::workspace_isolation::{
    acquire_isolated_workspace, create_task_worktree, git_command, git_output, release_isolated_workspace,
    remove_task_worktree, repo_git_lock, restore_task_worktree, worktree_diff, IsolatedWorkspace, IsolationBackend,
};

use super::*;

const MAX_DIFF_BYTES: usize = 64 * 1024;
// Commits made for an agent must not depend on the user's signing setup, which can ask for a password.
const AGENT_IDENTITY: [&str; 6] =
    ["-c", "user.name=Nola Agent", "-c", "user.email=agent@nola.local", "-c", "commit.gpgsign=false"];

fn git_as_agent(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_output(dir, &[&AGENT_IDENTITY[..], args].concat())
}

fn git_path_exists(dir: &Path, name: &str) -> bool {
    git_output(dir, &["rev-parse", "--path-format=absolute", "--git-path", name])
        .is_ok_and(|path| Path::new(path.trim_end_matches(['\r', '\n'])).exists())
}

fn is_ancestor(dir: &Path, commit: &str, of: &str) -> bool {
    git_command(dir).args(["merge-base", "--is-ancestor", commit, of]).output().is_ok_and(|out| out.status.success())
}

fn head_of(dir: &Path) -> Result<String, String> { git_output(dir, &["rev-parse", "HEAD"]).map(|oid| oid.trim().to_owned()) }

/// Files the workspace has not committed. Work in a checkout starts from the last commit and cannot see them.
pub(super) fn uncommitted_files(workspace: &Path) -> Vec<String> {
    git_output(workspace, &["status", "--porcelain", "--untracked-files=normal"]).unwrap_or_default()
        .lines().filter_map(|line| line.get(3..)).map(|path| path.trim_matches('"').to_owned()).take(20).collect()
}

/// Files a commit would bring in that the workspace holds in another, uncommitted form.
fn uncommitted_files_touched_by(workspace: &Path, commit: &str) -> Vec<String> {
    let names = |args: &[&str]| -> HashSet<String> {
        git_output(workspace, args).unwrap_or_default().split('\0').filter(|name| !name.is_empty()).map(str::to_owned).collect()
    };
    let incoming = names(&["diff", "-z", "--name-only", "--no-renames", &format!("HEAD...{commit}")]);
    let mut touched: Vec<String> = names(&["diff", "-z", "--name-only", "--no-renames", "--no-relative", "HEAD"]).into_iter()
        .chain(names(&["ls-files", "-z", "--others", "--exclude-standard", "--full-name", ":/"]))
        .filter(|name| incoming.contains(name)).collect();
    touched.sort();
    touched.truncate(12);
    touched
}

/// Every item `item` builds on, directly or not, in the order they were created.
pub(super) fn upstream_of<'a>(item: &WorkItem, items: &'a [WorkItem]) -> Vec<&'a WorkItem> {
    let by_id: HashMap<&str, &WorkItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();
    let (mut found, mut stack) = (HashSet::new(), item.depends_on.clone());
    while let Some(id) = stack.pop() {
        if let Some(dep) = by_id.get(id.as_str()) {
            if found.insert(dep.id.as_str()) { stack.extend(dep.depends_on.iter().cloned()); }
        }
    }
    items.iter().filter(|i| found.contains(i.id.as_str())).collect()
}

fn sandbox_of(item: &WorkItem, workspace: &Path) -> Option<IsolatedWorkspace> {
    if item.branch.is_some() { return None; }
    Some(IsolatedWorkspace {
        work_id: item.id.clone(),
        backend: item.isolation.as_deref().and_then(IsolationBackend::parse).unwrap_or(IsolationBackend::CowReflink),
        base_root: workspace.to_path_buf(), work_path: PathBuf::from(item.worktree_path.as_deref()?),
        branch_name: None, repo_root: None,
    })
}

fn branch_name(item: &WorkItem) -> String {
    let short = |id: &str| id.chars().take(12).collect::<String>();
    format!("nola-agent/{}/{}", short(&item.run_id), short(&item.id))
}

/// Bring back a copy whose folder was deleted. Its result is still in the repository.
pub(super) fn restore(workspace: &Path, item: &WorkItem) {
    let (Some(path), Some(branch)) = (item.worktree_path.as_deref().map(Path::new), item.branch.as_deref()) else { return };
    if path.is_dir() { return; }
    if let Err(error) = restore_task_worktree(workspace, path, branch, item.state.head_oid.as_deref()) {
        eprintln!("nola: could not bring back the copy of {}: {error}", item.id);
        return;
    }
    if let Some(folder) = item.state.work_dir.as_deref() { let _ = std::fs::create_dir_all(folder); }
}

/// Remove a copy no record names: Nola was closed right after making it.
pub(super) fn remove_unrecorded(workspace: &Path, item: &WorkItem) {
    let (checkout, branch) = (workspace.join(".nola/worktrees").join(&item.id), branch_name(item));
    if checkout.exists() || git_output(workspace, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
        if let Err(error) = remove_task_worktree(workspace, &checkout, Some(&branch)) { eprintln!("nola: could not remove the copy of {}: {error}", item.id); }
    }
    for (backend, folder) in [(IsolationBackend::CowReflink, item.id.clone()), (IsolationBackend::LayerFs, format!("layerfs-{}", item.id))] {
        let path = workspace.join(".nola/sandboxes").join(folder);
        if !path.exists() { continue; }
        let copy = IsolatedWorkspace { work_id: item.id.clone(), backend, base_root: workspace.to_path_buf(), work_path: path, branch_name: None, repo_root: None };
        if let Err(error) = release_isolated_workspace(&copy) { eprintln!("nola: could not remove the copy of {}: {error}", item.id); }
    }
}

/// Give the item its own copy, including the finished work it depends on.
pub(super) fn provision(workspace: &Path, item: &mut WorkItem, items: &[WorkItem]) -> Result<(), String> {
    let requested = item.isolation.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
    let backend = requested.map(|name| IsolationBackend::parse(name).ok_or_else(|| format!("unsupported isolation '{name}'"))).transpose()?;
    // A repository without commits has nothing to check out.
    let git = git_output(workspace, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    remove_unrecorded(workspace, item);
    let ready: Vec<&WorkItem> = upstream_of(item, items).into_iter()
        .filter(|dep| matches!(dep.status, WorkItemStatus::ReadyToMerge | WorkItemStatus::Merged)).collect();
    if !matches!(backend, None | Some(IsolationBackend::GitWorktree)) || !git {
        if backend == Some(IsolationBackend::GitWorktree) { return Err("git worktree isolation needs a repository with at least one commit".into()); }
        let copy = acquire_isolated_workspace(workspace, &item.id, backend)?;
        for dep in ready.iter().filter(|dep| dep.status == WorkItemStatus::ReadyToMerge) {
            let Some(upstream) = sandbox_of(dep, workspace) else { continue };
            copy.include_changes_of(&upstream).map_err(|e| {
                let _ = release_isolated_workspace(&copy);
                format!("could not start from the result of '{}': {e}", dep.title)
            })?;
        }
        item.branch = None;
        item.isolation = Some(match copy.backend {
            IsolationBackend::LayerFs => "layerfs", IsolationBackend::CowReflink => "cow", IsolationBackend::GitWorktree => "worktree",
        }.into());
        item.worktree_path = Some(copy.work_path.display().to_string());
        return Ok(());
    }
    let branch = branch_name(item);
    let tree = create_task_worktree(workspace, &item.id, &branch, "HEAD")?;
    let started = (|| {
        for dep in &ready {
            let Some(commit) = dep.state.head_oid.as_deref() else { continue };
            if is_ancestor(&tree.root, commit, "HEAD") { continue; }
            if let Err(error) = git_as_agent(&tree.root, &["merge", "--no-edit", "-m", &format!("merge(agent): start from {}", dep.title), commit]) {
                let files = conflicted_files(&tree.root);
                return Err(format!("the results this task builds on do not fit together ('{}'): {}", dep.title,
                    if files.is_empty() { error } else { files.join(", ") }));
            }
        }
        head_of(&tree.root)
    })();
    match started {
        Ok(base) => {
            item.branch = Some(branch);
            item.isolation = Some("worktree".into());
            item.worktree_path = Some(tree.root.display().to_string());
            item.state.work_dir = (tree.work_dir != tree.root).then(|| tree.work_dir.display().to_string());
            item.state.base_oid = Some(base);
            Ok(())
        }
        Err(error) => {
            let _ = remove_task_worktree(workspace, &tree.root, Some(&branch));
            Err(error)
        }
    }
}

fn conflicted_files(dir: &Path) -> Vec<String> {
    git_output(dir, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().take(12).map(str::to_owned).collect()
}

/// Commit whatever the agent left uncommitted and return the commit that holds its result.
fn commit_all(root: &Path, item: &WorkItem) -> Result<String, String> {
    if !git_output(root, &["status", "--porcelain"])?.trim().is_empty() {
        git_as_agent(root, &["add", "-A"]).map_err(|e| format!("could not stage the result: {e}"))?;
        // Only commit if `git add -A` actually staged changes (avoids failing on dirty-only submodules).
        if git_output(root, &["diff", "--cached", "--quiet"]).is_err() {
            git_as_agent(root, &["commit", "-q", "-m", &format!("chore(agent): {} ({})", item.title, item.backend)])
                .map_err(|e| format!("could not commit the result: {e}"))?;
        }
    }
    head_of(root)
}

/// Save the agent's result as a commit, before anything else runs in the copy.
pub(super) fn commit_result(item: &WorkItem) -> Result<Option<String>, String> {
    let (Some(path), Some(_)) = (item.worktree_path.as_deref(), item.branch.as_deref()) else { return Ok(None) };
    commit_all(Path::new(path), item).map(Some)
}

/// Count what the copy of an item has changed so far, committed or not.
pub(super) fn count_changes(workspace: &Path, item: &mut WorkItem) -> Result<(), String> {
    (item.state.files_changed, item.state.insertions, item.state.deletions) = (0, 0, 0);
    if let Some(copy) = sandbox_of(item, workspace) {
        item.state.files_changed = copy.collect_modified_files()?.len();
    } else if let Some(path) = item.worktree_path.as_deref() {
        let diff = worktree_diff(Path::new(path), &base_of(workspace, item))?;
        (item.state.files_changed, item.state.insertions, item.state.deletions) = (diff.files_changed, diff.insertions, diff.deletions);
    }
    Ok(())
}

/// Record what a finished item changed. An item that changed nothing gives its copy back.
pub(super) fn seal(workspace: &Path, item: &mut WorkItem) -> Result<WorkItemStatus, String> {
    if let (Some(path), None) = (item.worktree_path.clone(), sandbox_of(item, workspace)) {
        let root = Path::new(&path);
        // `commit_result` ran before the check. New files since then are what the check
        // left behind, such as reports. Changes to existing files are kept: a check can format code.
        if item.verify_cmd.is_some() { let _ = git_output(root, &["clean", "-fdq", "--", ":/"]); }
        // The agent can have switched branches in its checkout: its HEAD is the result.
        item.state.head_oid = Some(commit_all(root, item)?);
    }
    count_changes(workspace, item)?;
    if item.state.files_changed > 0 { return Ok(WorkItemStatus::ReadyToMerge); }
    release(workspace, item);
    Ok(WorkItemStatus::Completed)
}

/// Older records did not store where the work started.
fn base_of(workspace: &Path, item: &WorkItem) -> String {
    item.state.base_oid.clone().unwrap_or_else(|| {
        let root = item.worktree_path.as_deref().map_or(workspace, Path::new);
        head_of(workspace).and_then(|head| git_output(root, &["merge-base", "HEAD", &head]))
            .map_or_else(|_| "HEAD".into(), |oid| oid.trim().to_owned())
    })
}

/// Remove the item's copy and forget it.
pub(super) fn release(workspace: &Path, item: &mut WorkItem) {
    if let Some(path) = item.worktree_path.clone() {
        let removed = match sandbox_of(item, workspace) {
            Some(copy) => release_isolated_workspace(&copy),
            None => remove_task_worktree(workspace, Path::new(&path), item.branch.as_deref()),
        };
        if let Err(error) = removed { eprintln!("nola: could not remove the copy of {}: {error}", item.id); return; }
    }
    item.worktree_path = None;
    item.branch = None;
    item.state.work_dir = None;
    item.state.base_oid = None;
}

/// Give back the copy of a stopped item, unless it holds changes worth continuing.
pub(super) fn release_if_untouched(workspace: &Path, item: &mut WorkItem) {
    if item.worktree_path.is_none() { return remove_unrecorded(workspace, item); }
    if count_changes(workspace, item).is_ok() && item.state.files_changed == 0 { release(workspace, item); }
}

pub(super) fn diff_report(workspace: &Path, item: WorkItem) -> Result<WorkDiffReport, String> {
    let mut report = WorkDiffReport {
        work_id: item.id.clone(), branch: item.branch.clone(), worktree_path: item.worktree_path.clone(), status: item.status,
        git_status: String::new(), diff_stat: String::new(), diff_patch: String::new(), verify_output: item.verify_output.clone(),
    };
    let Some(root) = item.worktree_path.as_deref().map(Path::new) else { return Ok(report) };
    restore(workspace, &item);
    if !root.is_dir() { return Err(COPY_IS_GONE.into()); }
    if let Some(copy) = sandbox_of(&item, workspace) {
        let diff = copy.collect_diff()?;
        let rows = |mark: &str, paths: &[PathBuf]| paths.iter().map(|p| format!("{mark} {}", p.display())).collect::<Vec<_>>();
        report.git_status = [rows("M", &diff.upsert), rows("D", &diff.delete)].concat().join("\n");
        report.diff_stat = format!("{} file(s) changed", diff.all_paths().len());
        if !diff.conflicts.is_empty() {
            report.diff_stat.push_str(&format!(", {} also changed in the workspace: {}", diff.conflicts.len(), rows("", &diff.conflicts).join(",")));
        }
        return Ok(report);
    }
    let diff = worktree_diff(root, &base_of(workspace, &item))?;
    report.git_status = diff.status;
    report.diff_stat = diff.stat;
    report.diff_patch = truncate_utf8(&diff.patch, MAX_DIFF_BYTES);
    Ok(report)
}

/// Bring one commit into the workspace. A failed merge leaves the workspace as it was.
fn merge_commit(workspace: &Path, commit: &str, message: &str) -> Result<(), String> {
    // Aborting is only safe for a merge started here, never for one the user has open.
    for (file, what) in [("MERGE_HEAD", "merge"), ("rebase-merge", "rebase"), ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert")] {
        if git_path_exists(workspace, file) { return Err(format!("the workspace has an unfinished {what}. Finish it first, then merge again")); }
    }
    let Err(error) = git_as_agent(workspace, &["merge", "--no-ff", "--no-edit", "-m", message, commit]) else { return Ok(()) };
    let files = conflicted_files(workspace);
    if git_path_exists(workspace, "MERGE_HEAD") {
        let abort_res = git_output(workspace, &["merge", "--abort"]);
        if abort_res.is_err() || git_path_exists(workspace, "MERGE_HEAD") {
            return Err(format!(
                "merge conflict and automatic `git merge --abort` failed ({}); manual cleanup in workspace is required",
                abort_res.err().unwrap_or_else(|| "MERGE_HEAD still present".into())
            ));
        }
    }
    if !files.is_empty() { return Err(format!("merge conflict (merge aborted, the work is kept) in: {}", files.join(", "))); }
    let touched = uncommitted_files_touched_by(workspace, commit);
    Err(if touched.is_empty() { format!("merge refused (nothing changed, the work is kept): {error}") }
        else { format!("the workspace has uncommitted changes in the same files: {}. Commit or stash them, then merge again", touched.join(", ")) })
}

/// Held while a copy moves into the workspace or goes away. The file keeps out the other
/// processes that work with the same database.
pub(super) fn merge_guard(store: &Store) -> impl Drop {
    struct Guard { _file: Option<std::fs::File>, _process: std::sync::MutexGuard<'static, ()> }
    impl Drop for Guard { fn drop(&mut self) {} }
    static MERGE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let process = MERGE_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    let file = store.database_path().ok().flatten().and_then(|database| {
        let mut name = database.into_os_string();
        name.push(".merge.lock");
        let file = std::fs::File::options().create(true).truncate(false).write(true).open(name).ok()?;
        file.lock().ok().map(|()| file)
    });
    Guard { _file: file, _process: process }
}

/// Apply a finished item to the workspace. The caller holds `merge_guard`, saves
/// the item and removes its copy afterwards.
pub(super) fn merge(workspace: &Path, item: &mut WorkItem) -> Result<(), String> {
    let path = item.worktree_path.clone().ok_or("this work item has no changes to merge")?;
    let root = Path::new(&path);
    // Saving can fail after a merge. Merging again must then still succeed.
    let merged_before = !root.exists() && item.state.head_oid.as_deref().is_some_and(|head| is_ancestor(workspace, head, "HEAD"));
    if !merged_before {
        restore(workspace, item);
        if !root.is_dir() { return Err(COPY_IS_GONE.into()); }
        if let Some(copy) = sandbox_of(item, workspace) {
            copy.apply_back_to_base()?;
        } else {
            let head = commit_all(root, item)?;
            let lock = repo_git_lock(workspace);
            let _repo = lock.lock().unwrap_or_else(|e| e.into_inner());
            merge_commit(workspace, &head, &format!("merge(agent): {} via {}", item.title, item.backend))?;
            item.state.head_oid = Some(head);
        }
    }
    item.status = WorkItemStatus::Merged;
    item.error = None;
    item.updated_at_ms = now_ms();
    Ok(())
}

/// True when the workspace already contains the result of this item, for
/// example because a later item that builds on it was merged.
pub(super) fn already_in_workspace(workspace: &Path, item: &WorkItem) -> bool {
    item.status == WorkItemStatus::ReadyToMerge && item.branch.is_some()
        && item.state.head_oid.as_deref().is_some_and(|head| is_ancestor(workspace, head, "HEAD"))
}

/// True when `other` has a copy that started from the result of `item` and still waits to be used.
pub(super) fn builds_on(item: &WorkItem, other: &WorkItem, items: &[WorkItem]) -> bool {
    other.worktree_path.is_some()
        && !matches!(other.status, WorkItemStatus::Merged | WorkItemStatus::Discarded | WorkItemStatus::Failed | WorkItemStatus::Cancelled)
        && upstream_of(other, items).iter().any(|dep| dep.id == item.id)
}
