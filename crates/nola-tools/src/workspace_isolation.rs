// SPDX-License-Identifier: AGPL-3.0-only
//! 3-tier isolated workspace provider for high-concurrency multi-agent clusters:
//! Tier 1 (`LayerFs`), Tier 2 (`CowReflink`), Tier 3 (`GitWorktree` with per-repo `repo_git_lock`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, OnceLock};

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

fn git_cmd(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    hidden_command("git").arg("-C").arg(dir).args(args).output()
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
        let mut applied = Vec::with_capacity(diff.upsert.len() + diff.delete.len());

        for rel in &diff.delete {
            if !is_safe_relative_path(rel) { continue; }
            let Some(dst) = resolve_safe_target_path(&target_root, &canon_target, rel, false)? else { continue };
            match fs::symlink_metadata(&dst) {
                Ok(meta) if meta.file_type().is_symlink() => return Err(format!("refusing to delete symlink target '{}'", dst.display())),
                Ok(meta) if meta.file_type().is_file() => {
                    fs::remove_file(&dst).map_err(|e| format!("failed to remove deleted file '{}': {e}", dst.display()))?;
                    applied.push(rel.clone());
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(format!("failed to stat target '{}': {e}", dst.display())),
            }
        }
        for rel in &diff.upsert {
            if !is_safe_relative_path(rel) { continue; }
            let src = self.work_path.join(rel);
            let Ok(meta) = fs::symlink_metadata(&src) else { continue };
            if !meta.file_type().is_file() { continue; }
            let Some(dst) = resolve_safe_target_path(&target_root, &canon_target, rel, true)? else { continue };
            if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                if dst_meta.file_type().is_symlink() {
                    return Err(format!("refusing to overwrite symlink target '{}'", dst.display()));
                }
                if dst_meta.file_type().is_dir() {
                    return Err(format!("refusing to overwrite directory target '{}' with a file", dst.display()));
                }
            }
            fs::copy(&src, &dst).map_err(|e| format!("failed to apply '{}' -> '{}': {e}", src.display(), dst.display()))?;
            applied.push(rel.clone());
        }
        applied.sort();
        applied.dedup();
        Ok(applied)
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
                Ok(())
            }
            IsolationBackend::GitWorktree => self.cleanup_worktree(),
        }
    }

    pub fn cleanup_worktree(&self) -> Result<(), String> {
        let repo_root = self.repo_root.as_deref().unwrap_or(self.base_root.as_path());
        let lock = repo_git_lock(repo_root);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(canon_work) = self.validate_removable_work_path()? {
            let work_str = canon_work.to_string_lossy().to_string();
            let _ = git_cmd(repo_root, &["worktree", "remove", "--force", &work_str]);
        }
        let _ = git_cmd(repo_root, &["worktree", "prune"]);
        if let Some(branch) = self.branch_name.as_deref() {
            let _ = git_cmd(repo_root, &["branch", "-D", branch]);
        }
        if let Some(canon_work) = self.validate_removable_work_path()? {
            fs::remove_dir_all(&canon_work)
                .map_err(|e| format!("failed to remove worktree directory '{}': {e}", canon_work.display()))?;
        }
        Ok(())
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
    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&sandbox_dir);
        return Err(err);
    }
    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(), backend: IsolationBackend::CowReflink,
        base_root: base_root.to_path_buf(), work_path: sandbox_dir,
        branch_name: None, repo_root: detect_git_repo_root(base_root),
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

fn cow_clone_file(src: &Path, dst: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if Command::new("cp").args(["-cp", "--"]).arg(src).arg(dst).output()
            .map_err(|e| format!("failed to run cp -cp: {e}"))?.status.success() {
            return Ok(());
        }
        remove_path_if_exists(dst);
        let fallback = Command::new("cp").args(["-p", "--"]).arg(src).arg(dst).output()
            .map_err(|e| format!("failed to run cp -p fallback: {e}"))?;
        if fallback.status.success() { return Ok(()); }
        remove_path_if_exists(dst);
        match fs::copy(src, dst) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "failed to clone '{}' -> '{}': {} (fs::copy fallback: {e})", src.display(), dst.display(), String::from_utf8_lossy(&fallback.stderr).trim()
            )),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let out = Command::new("cp").args(["--reflink=auto", "-p", "--"]).arg(src).arg(dst).output()
            .map_err(|e| format!("failed to run cp --reflink=auto -p: {e}"))?;
        if out.status.success() { return Ok(()); }
        remove_path_if_exists(dst);
        fs::copy(src, dst).map_err(|e| format!(
            "failed to clone '{}' -> '{}': {} (fs::copy fallback: {e})", src.display(), dst.display(), String::from_utf8_lossy(&out.stderr).trim()
        ))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        fs::copy(src, dst).map_err(|e| format!("failed to copy '{}' -> '{}': {e}", src.display(), dst.display()))?;
        Ok(())
    }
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
    upsert.dedup();
    delete.sort();
    delete.dedup();
    Ok(WorkspaceDiff { upsert, delete })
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

fn acquire_git_worktree(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let repo_root = detect_git_repo_root(base_root)
        .ok_or_else(|| format!("cannot create Git worktree: '{}' is not inside a Git repository", base_root.display()))?;
    if !git_has_valid_head(&repo_root) {
        return Err(format!("cannot create Git worktree: repository '{}' has an unborn HEAD (no commits yet)", repo_root.display()));
    }
    let worktree_dir = base_root.join(".nola/worktrees").join(safe_id);
    let branch_name = format!("nola-work-{safe_id}");
    let lock = repo_git_lock(&repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    if let Some(parent) = worktree_dir.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create worktrees dir '{}': {e}", parent.display()))?;
    }
    let worktree_str = worktree_dir.to_string_lossy().to_string();
    if worktree_dir.exists() {
        let _ = git_cmd(&repo_root, &["worktree", "remove", "--force", &worktree_str]);
        let _ = fs::remove_dir_all(&worktree_dir);
    }
    let _ = git_cmd(&repo_root, &["worktree", "prune"]);
    let out = git_cmd(&repo_root, &["worktree", "add", "-B", &branch_name, &worktree_str, "HEAD"])
        .map_err(|e| format!("failed to run git worktree add: {e}"))?;
    if !out.status.success() {
        return Err(format!("git worktree add failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(), backend: IsolationBackend::GitWorktree,
        base_root: base_root.to_path_buf(), work_path: worktree_dir,
        branch_name: Some(branch_name), repo_root: Some(repo_root),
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
    Ok(WorkspaceDiff { upsert, delete })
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
