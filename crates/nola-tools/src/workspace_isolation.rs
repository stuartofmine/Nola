// SPDX-License-Identifier: AGPL-3.0-only
//! 3-tier isolated workspace provider for high-concurrency multi-agent clusters:
//! Tier 1 (`LayerFs`), Tier 2 (`CowReflink`), Tier 3 (`GitWorktree` with per-repo `repo_git_lock`).
//!
//! Every task worktree in Nola is created and removed here (`create_task_worktree`,
//! `remove_task_worktree`), so location, locking and ignore rules stay the same.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::file_pipeline::canonicalize_clean;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IsolationBackend {
    LayerFs,
    CowReflink,
    GitWorktree,
}

impl IsolationBackend {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "layerfs" | "layer_fs" => Some(Self::LayerFs),
            "cow" | "reflink" | "cow_reflink" => Some(Self::CowReflink),
            "worktree" | "git_worktree" | "git" => Some(Self::GitWorktree),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDiff {
    pub upsert: Vec<PathBuf>,
    pub delete: Vec<PathBuf>,
    /// Paths changed here that also changed in the base workspace since the copy was made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<PathBuf>,
}

impl WorkspaceDiff {
    pub fn is_empty(&self) -> bool { self.upsert.is_empty() && self.delete.is_empty() }

    pub fn all_paths(&self) -> Vec<PathBuf> {
        let mut all = Vec::with_capacity(self.upsert.len() + self.delete.len());
        all.extend(self.upsert.iter().cloned());
        all.extend(self.delete.iter().cloned());
        all.sort();
        all.dedup();
        all
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsolatedWorkspace {
    pub work_id: String,
    pub backend: IsolationBackend,
    pub base_root: PathBuf,
    pub work_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<PathBuf>,
}

#[derive(Debug, Default, Clone)]
pub struct WorkspaceIsolationProvider;

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    crate::process_util::hide_console_window(&mut cmd);
    cmd
}

/// A Git command that can neither prompt for credentials nor open an editor.
pub fn git_command(dir: &Path) -> Command {
    let mut cmd = hidden_command("git");
    cmd.arg("-C").arg(dir).env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true")
        .stdin(std::process::Stdio::null());
    cmd
}

fn git_cmd(dir: &Path, args: &[&str]) -> std::io::Result<Output> { git_command(dir).args(args).output() }

/// Run Git in `dir` and return its standard output, or what it reported when it failed.
pub fn git_output(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_cmd(dir, args).map_err(|e| format!("failed to run git: {e}"))?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(output_detail(&out)) }
}

fn output_detail(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.trim().is_empty() { stderr.trim().to_string() } else { String::from_utf8_lossy(&out.stdout).trim().to_string() }
}

fn resolve_git_lock_key(path: &Path) -> PathBuf {
    if let Ok(out) = git_cmd(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !raw.is_empty() {
                let common = PathBuf::from(raw);
                return canonicalize_clean(&common).unwrap_or(common);
            }
        }
    }
    if let Some(root) = detect_git_repo_root(path) {
        return canonicalize_clean(&root).unwrap_or(root);
    }
    canonicalize_clean(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Global per-repo Git mutex table preventing concurrent `.git/index.lock` contention.
pub fn repo_git_lock(repo_root: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let table = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = resolve_git_lock_key(repo_root);
    let mut map = table.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

pub fn acquire_isolated_workspace(base: &Path, work_id: &str, preferred: Option<IsolationBackend>) -> Result<IsolatedWorkspace, String> {
    WorkspaceIsolationProvider.acquire(base, work_id, preferred)
}

pub fn release_isolated_workspace(ws: &IsolatedWorkspace) -> Result<(), String> {
    WorkspaceIsolationProvider.release(ws)
}

impl WorkspaceIsolationProvider {
    pub fn new() -> Self { Self }

    pub fn resolve_backend(base: &Path, preferred: Option<IsolationBackend>) -> IsolationBackend {
        if let Some(pref) = preferred { return pref; }
        if let Some(backend) = std::env::var("NOLA_WORKSPACE_ISOLATION").ok().and_then(|v| IsolationBackend::parse(&v)) {
            if backend != IsolationBackend::LayerFs || find_layerfs_binary().is_some() { return backend; }
        }
        if cfg!(any(target_os = "macos", target_os = "linux")) { return IsolationBackend::CowReflink; }
        if detect_git_repo_root(base).is_some_and(|root| git_has_valid_head(&root)) {
            IsolationBackend::GitWorktree
        } else {
            IsolationBackend::CowReflink
        }
    }

    pub fn acquire(&self, base: &Path, work_id: &str, preferred: Option<IsolationBackend>) -> Result<IsolatedWorkspace, String> {
        let base_root = canonicalize_clean(base)
            .map_err(|e| format!("failed to canonicalize base workspace '{}': {e}", base.display()))?;
        if !base_root.is_dir() {
            return Err(format!("base workspace '{}' is not a directory", base_root.display()));
        }
        let safe_id = sanitize_work_id(work_id)?;
        match Self::resolve_backend(&base_root, preferred) {
            IsolationBackend::LayerFs => acquire_layerfs(&base_root, &safe_id),
            IsolationBackend::CowReflink => acquire_cow_reflink(&base_root, &safe_id),
            IsolationBackend::GitWorktree => match acquire_git_worktree(&base_root, &safe_id) {
                Ok(ws) => Ok(ws),
                Err(err) if preferred.is_none() && err.contains("unborn HEAD") => acquire_cow_reflink(&base_root, &safe_id),
                Err(err) => Err(err),
            },
        }
    }

    pub fn release(&self, ws: &IsolatedWorkspace) -> Result<(), String> { ws.discard() }
}

impl IsolatedWorkspace {
    pub fn collect_diff(&self) -> Result<WorkspaceDiff, String> {
        match self.backend {
            IsolationBackend::GitWorktree => collect_git_worktree_diff(&self.work_path),
            IsolationBackend::CowReflink | IsolationBackend::LayerFs => collect_cow_diff(&self.base_root, &self.work_path),
        }
    }

    pub fn has_modifications(&self) -> Result<bool, String> { Ok(!self.collect_diff()?.is_empty()) }
    pub fn collect_modified_files(&self) -> Result<Vec<PathBuf>, String> { Ok(self.collect_diff()?.all_paths()) }

    pub fn apply_back_to_base(&self) -> Result<Vec<PathBuf>, String> {
        let diff = self.collect_diff()?;
        if !diff.conflicts.is_empty() {
            let shown: Vec<_> = diff.conflicts.iter().take(12).map(|p| p.display().to_string()).collect();
            return Err(format!(
                "{} file(s) also changed in the workspace after this copy was made (nothing was applied, the copy is kept): {}",
                diff.conflicts.len(), shown.join(", ")
            ));
        }
        if self.backend == IsolationBackend::LayerFs {
            let bin = find_layerfs_binary().ok_or_else(|| format!(
                "cannot commit LayerFs workspace '{}': layerfs binary not found on PATH or standard install paths (refusing to fall back to raw copy)",
                self.work_id
            ))?;
            let out = hidden_command(&bin).current_dir(&self.base_root)
                .args(["workspace", "unmount", &self.work_path.to_string_lossy()]).output()
                .map_err(|e| format!("failed to execute layerfs workspace unmount: {e}"))?;
            if !out.status.success() {
                return Err(format!("layerfs workspace unmount failed (installed layerfs may not support `workspace unmount`): {}", output_detail(&out)));
            }
            return Ok(diff.all_paths());
        }

        let target_root = if self.backend == IsolationBackend::GitWorktree {
            self.repo_root.clone().or_else(|| detect_git_repo_root(&self.base_root)).unwrap_or_else(|| self.base_root.clone())
        } else {
            self.base_root.clone()
        };
        let canon_target = canonicalize_clean(&target_root)
            .map_err(|e| format!("failed to canonicalize target workspace root '{}': {e}", target_root.display()))?;
        let mut planned_deletes = Vec::new();
        for rel in &diff.delete {
            if !is_safe_relative_path(rel) { continue; }
            let Some(dst) = resolve_safe_target_path(&target_root, &canon_target, rel, false)? else { continue };
            match fs::symlink_metadata(&dst) {
                Ok(meta) if meta.file_type().is_symlink() => return Err(format!("refusing to delete symlink target '{}'", dst.display())),
                Ok(meta) if meta.file_type().is_file() => planned_deletes.push((rel.clone(), dst)),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(format!("failed to stat target '{}': {e}", dst.display())),
            }
        }
        let mut planned_upserts = Vec::new();
        for rel in &diff.upsert {
            if !is_safe_relative_path(rel) { continue; }
            let src = self.work_path.join(rel);
            let Ok(meta) = fs::symlink_metadata(&src) else { continue };
            if !meta.file_type().is_file() { continue; }
            let Some(dst) = resolve_safe_target_path(&target_root, &canon_target, rel, false)? else { continue };
            if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                if dst_meta.file_type().is_symlink() {
                    return Err(format!("refusing to overwrite symlink target '{}'", dst.display()));
                }
                if dst_meta.file_type().is_dir() {
                    return Err(format!("refusing to overwrite directory target '{}' with a file", dst.display()));
                }
            }
            planned_upserts.push((rel.clone(), src));
        }

        let mut applied = Vec::with_capacity(planned_deletes.len() + planned_upserts.len());
        for (rel, dst) in planned_deletes {
            fs::remove_file(&dst).map_err(|e| format!("failed to remove deleted file '{}': {e}", dst.display()))?;
            applied.push(rel);
        }
        for (rel, src) in planned_upserts {
            let Some(dst) = resolve_safe_target_path(&target_root, &canon_target, &rel, true)? else { continue };
            fs::copy(&src, &dst).map_err(|e| format!("failed to apply '{}' -> '{}': {e}", src.display(), dst.display()))?;
            applied.push(rel);
        }
        applied.sort();
        applied.dedup();
        Ok(applied)
    }

    /// Put the finished, not yet applied changes of `upstream` into this fresh
    /// copy. They are part of its baseline, not of its own diff.
    pub fn include_changes_of(&self, upstream: &IsolatedWorkspace) -> Result<(), String> {
        let diff = upstream.collect_diff()?;
        if diff.is_empty() { return Ok(()); }
        let mut baseline = Baseline::load(&self.work_path).ok_or("this copy has no baseline")?;
        let canon = canonicalize_clean(&self.work_path)
            .map_err(|e| format!("failed to canonicalize '{}': {e}", self.work_path.display()))?;
        for rel in &diff.upsert {
            let Some(dst) = resolve_safe_target_path(&self.work_path, &canon, rel, true)? else { continue };
            cow_clone_file(&upstream.work_path.join(rel), &dst)?;
            let meta = fs::symlink_metadata(&dst).map_err(|e| format!("failed to stat '{}': {e}", dst.display()))?;
            if let Some(rel) = rel.to_str() {
                baseline.files.insert(rel.to_owned(), BaselineFile { sha256: Some(file_sha256(&dst)?), ..BaselineFile::of(&meta) });
            }
        }
        for rel in &diff.delete {
            let Some(dst) = resolve_safe_target_path(&self.work_path, &canon, rel, false)? else { continue };
            remove_path_if_exists(&dst);
            if let Some(rel) = rel.to_str() { baseline.files.remove(rel); }
        }
        baseline.save(&self.work_path)
    }

    fn validate_removable_work_path(&self) -> Result<Option<PathBuf>, String> {
        let meta = match fs::symlink_metadata(&self.work_path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("failed to stat work_path '{}': {e}", self.work_path.display())),
        };
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to remove symlink work_path '{}'", self.work_path.display()));
        }
        let canon_base = canonicalize_clean(&self.base_root)
            .map_err(|e| format!("failed to canonicalize base_root '{}': {e}", self.base_root.display()))?;
        let canon_work = canonicalize_clean(&self.work_path)
            .map_err(|e| format!("failed to canonicalize work_path '{}': {e}", self.work_path.display()))?;
        let container_name = match self.backend {
            IsolationBackend::CowReflink | IsolationBackend::LayerFs => "sandboxes",
            IsolationBackend::GitWorktree => "worktrees",
        };
        let expected_container = canon_base.join(".nola").join(container_name);
        let canon_container = canonicalize_clean(&expected_container).unwrap_or(expected_container);
        if canon_work == canon_base || canon_work == canon_container || !canon_work.starts_with(&canon_container) {
            return Err(format!(
                "refusing to remove work_path '{}' outside expected container '{}'",
                canon_work.display(), canon_container.display()
            ));
        }
        Ok(Some(canon_work))
    }

    pub fn discard(&self) -> Result<(), String> {
        match self.backend {
            IsolationBackend::LayerFs => discard_layerfs(self),
            IsolationBackend::CowReflink => {
                if let Some(canon_work) = self.validate_removable_work_path()? {
                    fs::remove_dir_all(&canon_work)
                        .map_err(|e| format!("failed to remove CoW sandbox '{}': {e}", canon_work.display()))?;
                }
                let _ = fs::remove_file(baseline_path(&self.work_path));
                Ok(())
            }
            IsolationBackend::GitWorktree => {
                self.validate_removable_work_path()?;
                remove_task_worktree(&self.base_root, &self.work_path, self.branch_name.as_deref())
            }
        }
    }
}

fn resolve_safe_target_path(target_root: &Path, canon_root: &Path, rel: &Path, create_parents: bool) -> Result<Option<PathBuf>, String> {
    if !is_safe_relative_path(rel) {
        return Err(format!("unsafe relative path '{}'", rel.display()));
    }
    let components: Vec<_> = rel.components().filter_map(|c| match c { Component::Normal(p) => Some(p), _ => None }).collect();
    if components.is_empty() { return Err(format!("empty relative path '{}'", rel.display())); }

    let mut cur = target_root.to_path_buf();
    for part in &components[..components.len() - 1] {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(format!(
                "refusing to traverse symlink directory component '{}' under '{}'", cur.display(), target_root.display()
            )),
            Ok(meta) if !meta.file_type().is_dir() => return Err(format!("path component '{}' is not a directory", cur.display())),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if create_parents {
                    fs::create_dir(&cur).map_err(|err| format!("failed to create parent directory '{}': {err}", cur.display()))?;
                } else {
                    return Ok(None);
                }
            }
            Err(e) => return Err(format!("failed to stat parent component '{}': {e}", cur.display())),
        }
    }
    let canon_parent = canonicalize_clean(&cur)
        .map_err(|e| format!("failed to canonicalize target parent '{}': {e}", cur.display()))?;
    if !canon_parent.starts_with(canon_root) {
        return Err(format!("target parent '{}' escapes workspace root '{}'", canon_parent.display(), canon_root.display()));
    }
    Ok(Some(cur.join(components[components.len() - 1])))
}

// --- Tier 1: LayerFs ---

fn find_layerfs_binary() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var("PATH").ok()
        .map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let hp = PathBuf::from(home);
        dirs.push(hp.join(".cargo/bin"));
        dirs.push(hp.join(".local/bin"));
    }
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    let bin = if cfg!(windows) { "layerfs.exe" } else { "layerfs" };
    dirs.into_iter().map(|d| d.join(bin)).find(|c| c.is_file())
}

fn acquire_layerfs(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let bin = find_layerfs_binary().ok_or_else(|| "layerfs binary not found on PATH or standard install paths".to_string())?;
    let mount_path = base_root.join(".nola/sandboxes").join(format!("layerfs-{safe_id}"));
    if let Some(parent) = mount_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create sandboxes dir '{}': {e}", parent.display()))?;
    }
    let fork_out = hidden_command(&bin).current_dir(base_root).args(["branch", "fork", safe_id]).output()
        .map_err(|e| format!("failed to execute layerfs branch fork: {e}"))?;
    if !fork_out.status.success() {
        return Err(format!("layerfs branch fork failed (installed layerfs may not support `branch fork`; use cow_reflink or git_worktree instead): {}", output_detail(&fork_out)));
    }
    let mount_out = hidden_command(&bin).current_dir(base_root)
        .args(["workspace", "mount", safe_id, &mount_path.to_string_lossy()]).output()
        .map_err(|e| {
            let _ = hidden_command(&bin).current_dir(base_root).args(["branch", "delete", safe_id]).output();
            format!("failed to execute layerfs workspace mount: {e}")
        })?;
    if !mount_out.status.success() {
        let _ = hidden_command(&bin).current_dir(base_root).args(["branch", "delete", safe_id]).output();
        return Err(format!("layerfs workspace mount failed (installed layerfs may not support `workspace mount`; use cow_reflink or git_worktree instead): {}", output_detail(&mount_out)));
    }
    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(), backend: IsolationBackend::LayerFs,
        base_root: base_root.to_path_buf(), work_path: mount_path,
        branch_name: Some(safe_id.to_string()), repo_root: detect_git_repo_root(base_root),
    })
}

fn discard_layerfs(ws: &IsolatedWorkspace) -> Result<(), String> {
    let bin = find_layerfs_binary().ok_or_else(|| format!(
        "cannot discard LayerFs workspace '{}': layerfs binary not found on PATH or standard install paths (refusing to remove potentially mounted path '{}')",
        ws.work_id, ws.work_path.display()
    ))?;
    let out = hidden_command(&bin).current_dir(&ws.base_root)
        .args(["workspace", "unmount", "--discard", &ws.work_path.to_string_lossy()]).output()
        .map_err(|e| format!("failed to execute layerfs workspace unmount --discard: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "layerfs workspace unmount --discard failed (refusing to remove potentially mounted path '{}'): {}",
            ws.work_path.display(), output_detail(&out)
        ));
    }
    if let Some(canon_work) = ws.validate_removable_work_path()? {
        fs::remove_dir_all(&canon_work)
            .map_err(|e| format!("failed to remove unmounted LayerFs directory '{}': {e}", canon_work.display()))?;
    }
    Ok(())
}

// --- Tier 2: CowReflink ---

fn acquire_cow_reflink(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let sandbox_dir = base_root.join(".nola/sandboxes").join(safe_id);
    if sandbox_dir.exists() {
        fs::remove_dir_all(&sandbox_dir).map_err(|e| format!("failed to clean existing sandbox '{}': {e}", sandbox_dir.display()))?;
    }
    fs::create_dir_all(&sandbox_dir).map_err(|e| format!("failed to create CoW sandbox '{}': {e}", sandbox_dir.display()))?;
    let repo_root = detect_git_repo_root(base_root);
    if repo_root.is_some() { ignore_task_folders(base_root); }
    let copy_result = (|| -> Result<(), String> {
        for entry in fs::read_dir(base_root).map_err(|e| format!("failed to read base workspace '{}': {e}", base_root.display()))? {
            let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
            let (name, src) = (entry.file_name(), entry.path());
            let dst = sandbox_dir.join(&name);
            // Other agents change these while the clone runs, and they only
            // describe checkouts of the base workspace.
            match name.to_str() {
                Some(".nola") => clone_dir_without(&src, &dst, &["sandboxes", "worktrees"])?,
                Some(".git") if src.is_dir() && !src.is_symlink() => clone_dir_without(&src, &dst, &["worktrees", "index.lock"])?,
                _ => cow_clone_entry(&src, &dst)?,
            }
        }
        Ok(())
    })();
    if let Err(err) = copy_result.and_then(|()| Baseline::record(&sandbox_dir)?.save(&sandbox_dir)) {
        let _ = fs::remove_dir_all(&sandbox_dir);
        return Err(err);
    }
    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(), backend: IsolationBackend::CowReflink,
        base_root: base_root.to_path_buf(), work_path: sandbox_dir, branch_name: None, repo_root,
    })
}

fn clone_dir_without(src: &Path, dst: &Path, skipped: &[&str]) -> Result<(), String> {
    if !fs::symlink_metadata(src).map_err(|e| format!("failed to stat '{}': {e}", src.display()))?.file_type().is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| format!("failed to create '{}': {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("failed to read '{}': {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
        let name = entry.file_name();
        if skipped.iter().all(|skip| name != *skip) { cow_clone_entry(&entry.path(), &dst.join(&name))?; }
    }
    Ok(())
}

fn remove_path_if_exists(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let _ = if meta.file_type().is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    }
}

fn cow_clone_entry(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("failed to stat '{}': {e}", src.display())),
    };
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(src).map_err(|e| format!("failed to read symlink '{}': {e}", src.display()))?;
        remove_path_if_exists(dst);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dst)
            .map_err(|e| format!("failed to recreate symlink '{}' -> '{}': {e}", dst.display(), target.display()))?;
        #[cfg(windows)]
        {
            let resolved_meta = fs::metadata(src).ok();
            let res = if resolved_meta.as_ref().is_some_and(|m| m.is_dir()) {
                std::os::windows::fs::symlink_dir(&target, dst)
            } else {
                std::os::windows::fs::symlink_file(&target, dst)
            };
            if let Err(e) = res {
                const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
                if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) {
                    if let Some(rmeta) = resolved_meta {
                        if rmeta.is_dir() {
                            fs::create_dir_all(dst).map_err(|ce| format!("failed to create directory '{}': {ce}", dst.display()))?;
                            for entry in fs::read_dir(src).map_err(|ce| format!("failed to read symlink target dir '{}': {ce}", src.display()))? {
                                let entry = entry.map_err(|ce| format!("failed to read directory entry: {ce}"))?;
                                cow_clone_entry(&entry.path(), &dst.join(entry.file_name()))?;
                            }
                            return Ok(());
                        } else if rmeta.is_file() {
                            return cow_clone_file(src, dst);
                        }
                    }
                }
                return Err(format!("failed to recreate symlink '{}' -> '{}': {e}", dst.display(), target.display()));
            }
        }
        return Ok(());
    }
    if ft.is_dir() {
        let entries = match fs::read_dir(src) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries.map_err(|e| format!("failed to read directory '{}': {e}", src.display()))?,
        };
        fs::create_dir_all(dst).map_err(|e| format!("failed to create directory '{}': {e}", dst.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
            cow_clone_entry(&entry.path(), &dst.join(entry.file_name()))?;
        }
        let _ = fs::set_permissions(dst, meta.permissions());
        return Ok(());
    }
    if ft.is_file() {
        return cow_clone_file(src, dst).or_else(|error| {
            // Lock and temporary files can disappear between listing and copying.
            if matches!(fs::symlink_metadata(src), Err(e) if e.kind() == ErrorKind::NotFound) {
                remove_path_if_exists(dst);
                Ok(())
            } else { Err(error) }
        });
    }
    Ok(())
}

/// Copies in process: the standard library clones blocks where the file system
/// can (APFS, Btrfs, XFS). The modification time is kept, for build caches and
/// for `Baseline`, which compares it.
fn cow_clone_file(src: &Path, dst: &Path) -> Result<(), String> {
    let copy = || -> std::io::Result<()> {
        let modified = fs::metadata(src)?.modified()?;
        fs::copy(src, dst)?;
        #[cfg(unix)]
        File::open(dst)?.set_modified(modified)?;
        #[cfg(not(unix))]
        let _ = modified;
        Ok(())
    };
    copy().map_err(|e| format!("failed to copy '{}' -> '{}': {e}", src.display(), dst.display()))
}

// --- What a copied workspace looked like when it was made ---

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct BaselineFile {
    len: u64,
    mtime_ns: u64,
    /// Set when the content came from another task's copy instead of the base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

impl BaselineFile {
    fn of(meta: &fs::Metadata) -> Self {
        let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        Self { len: meta.len(), mtime_ns, sha256: None }
    }

    fn same_stat(&self, meta: &fs::Metadata) -> bool {
        let now = Self::of(meta);
        meta.file_type().is_file() && self.len == now.len && self.mtime_ns == now.mtime_ns
    }
}

/// Without it a finished copy cannot tell its own edits from changes that
/// reached the base workspace later, and would write old files over them.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Baseline {
    files: BTreeMap<String, BaselineFile>,
}

fn baseline_path(work_path: &Path) -> PathBuf {
    let name = work_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    work_path.with_file_name(format!("{name}.baseline.json"))
}

impl Baseline {
    fn record(work_path: &Path) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        walk_regular_files(work_path, |_, rel, meta| {
            if let Some(rel) = rel.to_str() { files.insert(rel.to_owned(), BaselineFile::of(meta)); }
            Ok(())
        })?;
        Ok(Self { files })
    }

    /// Copies made by an older version have none.
    fn load(work_path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(baseline_path(work_path)).ok()?).ok()
    }

    fn save(&self, work_path: &Path) -> Result<(), String> {
        let path = baseline_path(work_path);
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, bytes).and_then(|()| fs::rename(&temp, &path))
            .map_err(|e| format!("failed to save '{}': {e}", path.display()))
    }

    fn base_unchanged(&self, rel: &str, base_file: &Path) -> Result<bool, String> {
        let current = fs::symlink_metadata(base_file).ok();
        Ok(match (self.files.get(rel), current) {
            (None, None) => true,
            (Some(entry), Some(meta)) => match &entry.sha256 {
                Some(hash) => meta.file_type().is_file() && meta.len() == entry.len && &file_sha256(base_file)? == hash,
                None => entry.same_stat(&meta),
            },
            _ => false,
        })
    }
}

fn file_sha256(path: &Path) -> Result<String, String> {
    fs::read(path).map(|bytes| nola_types::sha256_hex(&bytes))
        .map_err(|e| format!("failed to read '{}': {e}", path.display()))
}

fn walk_regular_files(root: &Path, mut cb: impl FnMut(&Path, &Path, &fs::Metadata) -> Result<(), String>) -> Result<(), String> {
    let mut stack = vec![PathBuf::new()];
    while let Some(rel_dir) = stack.pop() {
        let cur_dir = if rel_dir.as_os_str().is_empty() { root.to_path_buf() } else { root.join(&rel_dir) };
        let Ok(entries) = fs::read_dir(&cur_dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let rel_path = if rel_dir.as_os_str().is_empty() { PathBuf::from(&name) } else { rel_dir.join(&name) };
            if should_skip_diff_path(&rel_path) { continue; }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
            if meta.file_type().is_dir() { stack.push(rel_path); }
            else if meta.file_type().is_file() { cb(&entry.path(), &rel_path, &meta)?; }
        }
    }
    Ok(())
}

fn collect_cow_diff(base_root: &Path, work_path: &Path) -> Result<WorkspaceDiff, String> {
    let Some(baseline) = Baseline::load(work_path) else { return collect_cow_diff_without_baseline(base_root, work_path) };
    let mut diff = WorkspaceDiff::default();
    let mut present = HashSet::new();
    walk_regular_files(work_path, |full, rel, meta| {
        let key = rel.to_str();
        if let Some(key) = key {
            present.insert(key.to_owned());
            if baseline.files.get(key).is_some_and(|entry| entry.same_stat(meta)) { return Ok(()); }
        }
        let base_file = base_root.join(rel);
        // Rewritten with the same content, or already applied to the base.
        if fs::symlink_metadata(&base_file).is_ok_and(|b| b.file_type().is_file() && b.len() == meta.len())
            && files_identical(full, &base_file)? { return Ok(()); }
        if !baseline.base_unchanged(key.unwrap_or_default(), &base_file)? { diff.conflicts.push(rel.to_path_buf()); }
        diff.upsert.push(rel.to_path_buf());
        Ok(())
    })?;
    for rel in baseline.files.keys().filter(|rel| !present.contains(*rel)) {
        let (rel_path, base_file) = (PathBuf::from(rel), base_root.join(rel));
        // Something other than a regular file took its place, or the base lost it too.
        if fs::symlink_metadata(work_path.join(rel)).is_ok() || fs::symlink_metadata(&base_file).is_err() { continue; }
        if !baseline.base_unchanged(rel, &base_file)? { diff.conflicts.push(rel_path.clone()); }
        diff.delete.push(rel_path);
    }
    diff.upsert.sort();
    diff.delete.sort();
    diff.conflicts.sort();
    Ok(diff)
}

fn collect_cow_diff_without_baseline(base_root: &Path, work_path: &Path) -> Result<WorkspaceDiff, String> {
    let (mut upsert, mut delete) = (Vec::new(), Vec::new());
    walk_regular_files(work_path, |full, rel, meta| {
        let base_file = base_root.join(rel);
        let changed = match fs::symlink_metadata(&base_file) {
            Err(_) => true,
            Ok(bm) => !bm.file_type().is_file() || meta.len() != bm.len() || !files_identical(full, &base_file)?,
        };
        if changed { upsert.push(rel.to_path_buf()); }
        Ok(())
    })?;
    walk_regular_files(base_root, |_, rel, _| {
        if matches!(fs::symlink_metadata(work_path.join(rel)), Err(e) if e.kind() == ErrorKind::NotFound) {
            delete.push(rel.to_path_buf());
        }
        Ok(())
    })?;
    upsert.sort();
    delete.sort();
    Ok(WorkspaceDiff { upsert, delete, conflicts: Vec::new() })
}

/// True when `path` goes through Nola's private folder. The copies of tasks lie in it
/// as well, but what they hold are ordinary files of the project.
pub fn enters_private_folder(path: &str) -> bool {
    let path = path.trim().replace('\\', "/").to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    parts.iter().enumerate().any(|(at, part)| *part == ".nola" && !(
        matches!(parts.get(at + 1), Some(&("worktrees" | "sandboxes"))) && parts.len() > at + 2 && !parts.contains(&"..")
    ))
}

fn should_skip_diff_path(rel: &Path) -> bool {
    let mut comps = rel.components();
    match comps.next() {
        Some(Component::Normal(first)) if first == ".git" => true,
        Some(Component::Normal(first)) if first == ".nola" => {
            matches!(comps.next(), Some(Component::Normal(s)) if s == "sandboxes" || s == "worktrees")
        }
        _ => false,
    }
}

fn read_full_or_eof(file: &mut File, buf: &mut [u8], path: &Path) -> Result<usize, String> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("failed to read '{}': {e}", path.display())),
        }
    }
    Ok(total)
}

fn files_identical(a: &Path, b: &Path) -> Result<bool, String> {
    let mut fa = File::open(a).map_err(|e| format!("failed to open '{}': {e}", a.display()))?;
    let mut fb = File::open(b).map_err(|e| format!("failed to open '{}': {e}", b.display()))?;
    let (mut buf_a, mut buf_b) = ([0u8; 8192], [0u8; 8192]);
    loop {
        let (na, nb) = (read_full_or_eof(&mut fa, &mut buf_a, a)?, read_full_or_eof(&mut fb, &mut buf_b, b)?);
        if na != nb || buf_a[..na] != buf_b[..nb] { return Ok(false); }
        if na == 0 { return Ok(true); }
    }
}

// --- Tier 3: GitWorktree ---

fn detect_git_repo_root(base: &Path) -> Option<PathBuf> {
    let out = git_cmd(base, &["rev-parse", "--show-toplevel"]).ok()?;
    if !out.status.success() { return None; }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

fn git_has_valid_head(repo_root: &Path) -> bool {
    git_cmd(repo_root, &["rev-parse", "--verify", "HEAD"]).is_ok_and(|o| o.status.success())
}

/// One task's own checkout of a Git workspace.
#[derive(Debug, Clone)]
pub struct TaskWorktree {
    /// Top folder of the checkout.
    pub root: PathBuf,
    /// The folder in it that matches the workspace, which can be a subfolder of the repository.
    pub work_dir: PathBuf,
    pub branch: String,
    pub base_oid: String,
}

/// Create `<workspace>/.nola/worktrees/<name>` on the new branch `branch`,
/// starting from the commit `start`. An existing branch is never reused.
pub fn create_task_worktree(workspace: &Path, name: &str, branch: &str, start: &str) -> Result<TaskWorktree, String> {
    let name = sanitize_work_id(name)?;
    if detect_git_repo_root(workspace).is_none() {
        return Err(format!("cannot create Git worktree: '{}' is not inside a Git repository", workspace.display()));
    }
    let base_oid = git_output(workspace, &["rev-parse", "--verify", "--quiet", &format!("{start}^{{commit}}")])
        .map(|oid| oid.trim().to_owned())
        .map_err(|_| format!("cannot create Git worktree: '{start}' is not a commit in '{}' (a new repository has an unborn HEAD)", workspace.display()))?;
    let prefix = git_output(workspace, &["rev-parse", "--show-prefix"])?.trim_end_matches(['\r', '\n']).to_owned();
    let lock = repo_git_lock(workspace);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    ignore_task_folders(workspace);
    let parent = workspace.join(".nola/worktrees");
    fs::create_dir_all(&parent).map_err(|e| format!("failed to create worktrees dir '{}': {e}", parent.display()))?;
    let root = canonicalize_clean(&parent).unwrap_or(parent).join(name);
    git_output(workspace, &["worktree", "add", "-b", branch, "--", &root.to_string_lossy(), &base_oid])
        .map_err(|e| format!("git worktree add failed: {e}"))?;
    let work_dir = if prefix.is_empty() { root.clone() } else { root.join(&prefix) };
    // The workspace folder itself can still be untracked.
    fs::create_dir_all(&work_dir).map_err(|e| format!("failed to create '{}': {e}", work_dir.display()))?;
    copy_worktree_includes(workspace, &work_dir);
    Ok(TaskWorktree { root, work_dir, branch: branch.to_owned(), base_oid })
}

/// Bring back a checkout whose folder was deleted. Its commits are still on `branch`;
/// `result` is the last commit known to be its own, which can lie on another branch.
pub fn restore_task_worktree(workspace: &Path, root: &Path, branch: &str, result: Option<&str>) -> Result<(), String> {
    let lock = repo_git_lock(workspace);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let commit = |name: &str| git_output(workspace, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).map(|oid| oid.trim().to_owned());
    let newer = |tip: &str, than: &str| git_command(workspace).args(["merge-base", "--is-ancestor", than, tip]).output().is_ok_and(|out| out.status.success());
    let start = match (commit(&format!("refs/heads/{branch}")), result.map(commit)) {
        (Ok(tip), Some(Ok(result))) => if newer(&tip, &result) { tip } else { result },
        (Ok(only), _) | (Err(_), Some(Ok(only))) => only,
        (Err(error), _) => return Err(error),
    };
    git_output(workspace, &["worktree", "prune"])?;
    git_output(workspace, &["worktree", "add", "-B", branch, "--", &root.to_string_lossy(), &start]).map(|_| ())
}

/// Remove a checkout made by `create_task_worktree`, and its branch.
pub fn remove_task_worktree(workspace: &Path, root: &Path, branch: Option<&str>) -> Result<(), String> {
    let lock = repo_git_lock(workspace);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if fs::symlink_metadata(root).is_ok() {
        let removed = git_output(workspace, &["worktree", "remove", "--force", "--force", "--", &root.to_string_lossy()]);
        // Git leaves the folder behind when it no longer knows the checkout.
        // Only ever delete inside this workspace's own task folders.
        let ours = [".nola/worktrees", ".nola-worktrees"].iter().any(|dir| {
            canonicalize_clean(&workspace.join(dir)).is_ok_and(|dir| canonicalize_clean(root).is_ok_and(|root| root.parent() == Some(&dir)))
        });
        if ours && fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) { let _ = fs::remove_dir_all(root); }
        if fs::symlink_metadata(root).is_ok() {
            return Err(format!("failed to remove worktree '{}': {}", root.display(), removed.err().unwrap_or_default()));
        }
    }
    let _ = git_output(workspace, &["worktree", "prune"]);
    if let Some(branch) = branch { let _ = git_output(workspace, &["branch", "-D", "--", branch]); }
    Ok(())
}

/// True when the checkout holds edits, or commits the workspace does not have yet.
/// Also true when Git cannot tell, so that nothing is removed on a guess.
pub fn task_worktree_changed(workspace: &Path, root: &Path, branch: &str) -> bool {
    let clean = git_output(root, &["status", "--porcelain"]).is_ok_and(|s| s.trim().is_empty());
    let ahead = || -> Result<bool, String> {
        let (tip, head) = (git_output(root, &["rev-parse", "HEAD"])?, git_output(workspace, &["rev-parse", "HEAD"])?);
        let count = git_output(workspace, &["rev-list", "--count", tip.trim(), branch, "--not", head.trim()])?;
        Ok(count.trim() != "0")
    };
    !clean || ahead().unwrap_or(true)
}

/// What a checkout changed since a commit.
#[derive(Debug, Clone, Default)]
pub struct WorktreeDiff {
    /// One line per file: its state, a tab, and its path. A renamed file has the old path before the new one.
    pub status: String,
    /// Files that are not committed yet.
    pub uncommitted: usize,
    pub stat: String,
    pub patch: String,
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
}

/// Compare a checkout with the commit `base`: commits, edits and new files alike.
/// Uses a private index, so an agent working in the checkout is not disturbed.
pub fn worktree_diff(root: &Path, base: &str) -> Result<WorktreeDiff, String> {
    struct PrivateIndex(PathBuf);
    impl Drop for PrivateIndex { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }
    let index = git_output(root, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    let index = PathBuf::from(index.trim_end_matches(['\r', '\n']));
    let private = PrivateIndex(index.with_file_name(format!("nola-diff-{}", nola_types::new_id())));
    // The copied index only saves Git from hashing unchanged files again.
    let _ = fs::copy(&index, &private.0);
    let git = |args: &[&str]| -> Result<String, String> {
        let out = git_command(root).env("GIT_INDEX_FILE", &private.0).args(args).output()
            .map_err(|e| format!("failed to run git: {e}"))?;
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(output_detail(&out)) }
    };
    git(&["add", "-A", "--", ":/"])?;
    let mut diff = WorktreeDiff {
        status: git(&["diff", "--cached", "--name-status", base])?.trim_end().to_owned(),
        uncommitted: git_output(root, &["status", "--porcelain", "--untracked-files=all"])?.lines().count(),
        stat: git(&["diff", "--cached", "--stat", base])?.trim_end().to_owned(),
        patch: git(&["diff", "--cached", base])?,
        ..WorktreeDiff::default()
    };
    for line in git(&["diff", "--cached", "--numstat", base])?.lines() {
        let mut fields = line.split('\t');
        // Binary files report "-" instead of a count.
        let mut count = || fields.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        let (added, removed) = (count(), count());
        diff.files_changed += 1;
        diff.insertions += added;
        diff.deletions += removed;
    }
    Ok(diff)
}

/// Task copies live inside the workspace. Keep them out of its `git status` and
/// its searches, without touching a file the user commits.
fn ignore_task_folders(workspace: &Path) {
    const RULES: &str = "**/.nola/worktrees/\n**/.nola/sandboxes/\n";
    let Ok(path) = git_output(workspace, &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]) else { return };
    let path = PathBuf::from(path.trim_end_matches(['\r', '\n']));
    let current = fs::read_to_string(&path).unwrap_or_default();
    if RULES.lines().all(|rule| current.lines().any(|line| line.trim() == rule)) { return; }
    if let Some(parent) = path.parent() { let _ = fs::create_dir_all(parent); }
    let gap = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
    let _ = fs::write(&path, format!("{current}{gap}{RULES}"));
}

/// Copy the untracked files listed in `.worktreeinclude`, such as local settings.
fn copy_worktree_includes(workspace: &Path, work_dir: &Path) {
    let Ok(raw) = fs::read_to_string(workspace.join(".worktreeinclude")) else { return };
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let rel = Path::new(line);
        let src = workspace.join(rel);
        if !is_safe_relative_path(rel) || !fs::symlink_metadata(&src).is_ok_and(|m| m.is_file()) { continue; }
        let dst = work_dir.join(rel);
        if let Some(parent) = dst.parent() { let _ = fs::create_dir_all(parent); }
        let _ = fs::copy(&src, &dst);
    }
}

fn acquire_git_worktree(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let branch = format!("nola-work-{safe_id}");
    let stale = base_root.join(".nola/worktrees").join(safe_id);
    if stale.exists() { remove_task_worktree(base_root, &stale, Some(&branch))?; }
    let made = create_task_worktree(base_root, safe_id, &branch, "HEAD")?;
    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(), backend: IsolationBackend::GitWorktree,
        base_root: base_root.to_path_buf(), work_path: made.root,
        branch_name: Some(made.branch), repo_root: detect_git_repo_root(base_root),
    })
}

fn collect_git_worktree_diff(work_path: &Path) -> Result<WorkspaceDiff, String> {
    let out = git_cmd(work_path, &["status", "--porcelain", "-uall", "-z"])
        .map_err(|e| format!("failed to run git status in worktree: {e}"))?;
    if !out.status.success() {
        return Err(format!("git status failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let (mut upsert, mut delete) = (Vec::new(), Vec::new());
    let mut entries = out.stdout.split(|&b| b == 0);
    while let Some(entry) = entries.next() {
        if entry.len() < 4 { continue; }
        let (x, y, path_bytes) = (entry[0], entry[1], &entry[3..]);
        let (is_rename, is_copy) = (x == b'R' || y == b'R', x == b'C' || y == b'C');
        let orig_bytes = if is_rename || is_copy { entries.next() } else { None };
        if is_rename {
            if let Some(orig) = orig_bytes.and_then(|b| std::str::from_utf8(b).ok()) {
                let old_rel = PathBuf::from(orig);
                if is_safe_relative_path(&old_rel) && !should_skip_diff_path(&old_rel) { delete.push(old_rel); }
            }
        }
        if let Ok(path_str) = std::str::from_utf8(path_bytes) {
            let rel = PathBuf::from(path_str);
            if !is_safe_relative_path(&rel) || should_skip_diff_path(&rel) { continue; }
            if is_rename || is_copy { if y != b'D' { upsert.push(rel); } }
            else if x == b'D' || y == b'D' { delete.push(rel); }
            else { upsert.push(rel); }
        }
    }
    upsert.sort();
    upsert.dedup();
    let upsert_set: HashSet<PathBuf> = upsert.iter().cloned().collect();
    delete.retain(|p| !upsert_set.contains(p));
    delete.sort();
    delete.dedup();
    Ok(WorkspaceDiff { upsert, delete, conflicts: Vec::new() })
}

// --- Helpers ---

fn sanitize_work_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let err = || Err(format!("invalid work_id '{raw}': must produce 1..=96 safe characters"));
    if trimmed.is_empty() { return err(); }
    let cleaned: String = trimmed.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() || cleaned.len() > 96 { return err(); }
    if cleaned != trimmed {
        let digest = nola_types::sha256_hex(trimmed.as_bytes());
        let suffix = &digest[..8];
        let max_prefix = 96 - 1 - suffix.len();
        let prefix = if cleaned.len() > max_prefix { cleaned[..max_prefix].trim_end_matches('-') } else { cleaned.as_str() };
        Ok(format!("{prefix}-{suffix}"))
    } else {
        Ok(cleaned)
    }
}

fn is_safe_relative_path(path: &Path) -> bool {
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    has_normal
}
