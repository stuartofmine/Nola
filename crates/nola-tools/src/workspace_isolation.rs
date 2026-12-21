// SPDX-License-Identifier: Apache-2.0
//! 3-tier isolated workspace provider for high-concurrency multi-agent clusters:
//! - Tier 1 (`LayerFs`): explicit opt-in `layerfs` CLI workspace fork/mount/unmount.
//! - Tier 2 (`CowReflink`): native zero-privilege Copy-on-Write clone (`cp -cp` on macOS APFS,
//!   `cp --reflink=auto -p` on Linux Btrfs/XFS) preserving build caches and working on both Git
//!   and non-Git directories.
//! - Tier 3 (`GitWorktree`): serialized `git worktree add/remove` guarded by a global per-repo
//!   mutex (`repo_git_lock`) keyed by canonical `--git-common-dir` so 20+ concurrent agents never
//!   race on `.git/index.lock`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// Supported workspace isolation backends ordered by tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IsolationBackend {
    LayerFs,
    CowReflink,
    GitWorktree,
}

impl IsolationBackend {
    /// Parse a backend name from environment or config (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "layerfs" | "layer_fs" => Some(Self::LayerFs),
            "cow" | "reflink" | "cow_reflink" => Some(Self::CowReflink),
            "worktree" | "git_worktree" | "git" => Some(Self::GitWorktree),
            _ => None,
        }
    }
}

/// Structured diff of regular files changed inside an isolated workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDiff {
    /// Relative paths created or modified in the isolated workspace.
    pub upsert: Vec<PathBuf>,
    /// Relative paths deleted (or renamed away) in the isolated workspace.
    pub delete: Vec<PathBuf>,
}

impl WorkspaceDiff {
    /// Returns `true` when neither upserts nor deletions were detected.
    pub fn is_empty(&self) -> bool {
        self.upsert.is_empty() && self.delete.is_empty()
    }

    /// Returns a sorted, deduplicated list of all touched relative paths (`upsert` + `delete`).
    pub fn all_paths(&self) -> Vec<PathBuf> {
        let mut all = Vec::with_capacity(self.upsert.len() + self.delete.len());
        all.extend(self.upsert.iter().cloned());
        all.extend(self.delete.iter().cloned());
        all.sort();
        all.dedup();
        all
    }
}

/// Handle to an acquired isolated workspace.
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

/// Stateless provider coordinating 3-tier workspace isolation.
#[derive(Debug, Default, Clone)]
pub struct WorkspaceIsolationProvider;

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    crate::process_util::hide_console_window(&mut cmd);
    cmd
}

/// Resolve the canonical lock key for a Git repository so subdirectories and linked worktrees
/// share the exact same mutex keyed by the canonical `--git-common-dir`.
fn resolve_git_lock_key(path: &Path) -> PathBuf {
    if let Ok(output) = hidden_command("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
    {
        if output.status.success() {
            let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !raw.is_empty() {
                let common_dir = PathBuf::from(raw);
                return crate::file_pipeline::canonicalize_clean(&common_dir).unwrap_or(common_dir);
            }
        }
    }
    if let Some(root) = detect_git_repo_root(path) {
        return crate::file_pipeline::canonicalize_clean(&root).unwrap_or(root);
    }
    crate::file_pipeline::canonicalize_clean(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Global per-repo Git mutex table so concurrent `git worktree add` / `remove` calls
/// across 20+ agents never contend on `.git/index.lock`.
pub fn repo_git_lock(repo_root: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let table = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = resolve_git_lock_key(repo_root);
    let mut map = table.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// Acquire an isolated workspace for `work_id` rooted at `base`.
pub fn acquire_isolated_workspace(
    base: &Path,
    work_id: &str,
    preferred: Option<IsolationBackend>,
) -> Result<IsolatedWorkspace, String> {
    WorkspaceIsolationProvider.acquire(base, work_id, preferred)
}

/// Release and clean up an isolated workspace.
pub fn release_isolated_workspace(ws: &IsolatedWorkspace) -> Result<(), String> {
    WorkspaceIsolationProvider.release(ws)
}

impl WorkspaceIsolationProvider {
    pub fn new() -> Self {
        Self
    }

    /// Resolve which isolation backend should be used for `base`.
    pub fn resolve_backend(base: &Path, preferred: Option<IsolationBackend>) -> IsolationBackend {
        if let Some(pref) = preferred {
            return pref;
        }
        if let Ok(env_val) = std::env::var("NOLA_WORKSPACE_ISOLATION") {
            if let Some(backend) = IsolationBackend::parse(&env_val) {
                if backend != IsolationBackend::LayerFs || find_layerfs_binary().is_some() {
                    return backend;
                }
            }
        }
        // Tier 2 (CowReflink) is zero-privilege, preserves build caches, and works on
        // both Git and non-Git workspaces on macOS/Linux.
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            return IsolationBackend::CowReflink;
        }
        if detect_git_repo_root(base).is_some_and(|root| git_has_valid_head(&root)) {
            IsolationBackend::GitWorktree
        } else {
            IsolationBackend::CowReflink
        }
    }

    /// Acquire an isolated workspace using the requested or auto-selected backend.
    pub fn acquire(
        &self,
        base: &Path,
        work_id: &str,
        preferred: Option<IsolationBackend>,
    ) -> Result<IsolatedWorkspace, String> {
        let base_root = crate::file_pipeline::canonicalize_clean(base).map_err(|e| {
            format!(
                "failed to canonicalize base workspace '{}': {e}",
                base.display()
            )
        })?;
        if !base_root.is_dir() {
            return Err(format!(
                "base workspace '{}' is not a directory",
                base_root.display()
            ));
        }
        let safe_id = sanitize_work_id(work_id)?;
        let backend = Self::resolve_backend(&base_root, preferred);

        match backend {
            IsolationBackend::LayerFs => acquire_layerfs(&base_root, &safe_id),
            IsolationBackend::CowReflink => acquire_cow_reflink(&base_root, &safe_id),
            IsolationBackend::GitWorktree => match acquire_git_worktree(&base_root, &safe_id) {
                Ok(ws) => Ok(ws),
                Err(err) if preferred.is_none() && err.contains("unborn HEAD") => {
                    acquire_cow_reflink(&base_root, &safe_id)
                }
                Err(err) => Err(err),
            },
        }
    }

    /// Release and discard an isolated workspace.
    pub fn release(&self, ws: &IsolatedWorkspace) -> Result<(), String> {
        ws.discard()
    }
}

impl IsolatedWorkspace {
    /// Collect structured created/modified (`upsert`) and deleted/renamed-away (`delete`)
    /// relative paths inside this isolated workspace.
    pub fn collect_diff(&self) -> Result<WorkspaceDiff, String> {
        match self.backend {
            IsolationBackend::GitWorktree => collect_git_worktree_diff(&self.work_path),
            IsolationBackend::CowReflink | IsolationBackend::LayerFs => {
                collect_cow_diff(&self.base_root, &self.work_path)
            }
        }
    }

    /// Returns `true` if any file was created, modified, renamed, or deleted inside this workspace.
    pub fn has_modifications(&self) -> Result<bool, String> {
        Ok(!self.collect_diff()?.is_empty())
    }

    /// Collect relative paths of regular files created, modified, renamed, or deleted inside
    /// this isolated workspace compared against `self.base_root`.
    pub fn collect_modified_files(&self) -> Result<Vec<PathBuf>, String> {
        Ok(self.collect_diff()?.all_paths())
    }

    /// Apply modified/created/deleted files from this isolated workspace back into the base
    /// workspace (or `repo_root` for `GitWorktree`). Returns the relative paths applied.
    pub fn apply_back_to_base(&self) -> Result<Vec<PathBuf>, String> {
        let diff = self.collect_diff()?;
        if self.backend == IsolationBackend::LayerFs {
            let bin = find_layerfs_binary().ok_or_else(|| {
                format!(
                    "cannot commit LayerFs workspace '{}': layerfs binary not found on PATH or standard install paths (refusing to fall back to raw copy)",
                    self.work_id
                )
            })?;
            let output = hidden_command(&bin)
                .current_dir(&self.base_root)
                .args([
                    "workspace",
                    "unmount",
                    &self.work_path.to_string_lossy(),
                ])
                .output()
                .map_err(|e| format!("failed to execute layerfs workspace unmount: {e}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let detail = if !stderr.trim().is_empty() {
                    stderr.trim()
                } else {
                    stdout.trim()
                };
                return Err(format!(
                    "layerfs workspace unmount failed (installed layerfs may not support `workspace unmount`): {detail}"
                ));
            }
            return Ok(diff.all_paths());
        }

        // For GitWorktree, `git status --porcelain` emits paths relative to the Git repository
        // root (`self.repo_root`), so anchor destination writes/deletes there to avoid path
        // doubling when `self.base_root` is a subdirectory of the repository.
        let target_root: PathBuf = if self.backend == IsolationBackend::GitWorktree {
            self.repo_root
                .clone()
                .or_else(|| detect_git_repo_root(&self.base_root))
                .unwrap_or_else(|| self.base_root.clone())
        } else {
            self.base_root.clone()
        };
        let canon_target_root = crate::file_pipeline::canonicalize_clean(&target_root).map_err(|e| {
            format!(
                "failed to canonicalize target workspace root '{}': {e}",
                target_root.display()
            )
        })?;

        let mut applied = Vec::with_capacity(diff.upsert.len() + diff.delete.len());

        // Apply deletions first so case-only renames on case-insensitive filesystems succeed.
        for rel in &diff.delete {
            if !is_safe_relative_path(rel) {
                continue;
            }
            let Some(dst) =
                resolve_safe_target_path(&target_root, &canon_target_root, rel, false)?
            else {
                continue;
            };
            match fs::symlink_metadata(&dst) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "refusing to delete symlink target '{}'",
                            dst.display()
                        ));
                    }
                    if meta.file_type().is_file() {
                        fs::remove_file(&dst).map_err(|e| {
                            format!("failed to remove deleted file '{}': {e}", dst.display())
                        })?;
                        applied.push(rel.clone());
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(format!("failed to stat target '{}': {e}", dst.display()));
                }
            }
        }

        for rel in &diff.upsert {
            if !is_safe_relative_path(rel) {
                continue;
            }
            let src = self.work_path.join(rel);
            let meta = match fs::symlink_metadata(&src) {
                Ok(m) => m,
                Err(_) => continue,
            };
            // Never open symlinks, FIFOs, sockets, or device nodes.
            if !meta.file_type().is_file() {
                continue;
            }
            let Some(dst) =
                resolve_safe_target_path(&target_root, &canon_target_root, rel, true)?
            else {
                continue;
            };
            if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                if dst_meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing to overwrite symlink target '{}'",
                        dst.display()
                    ));
                }
                if dst_meta.file_type().is_dir() {
                    return Err(format!(
                        "refusing to overwrite directory target '{}' with a file",
                        dst.display()
                    ));
                }
            }
            fs::copy(&src, &dst).map_err(|e| {
                format!(
                    "failed to apply '{}' -> '{}': {e}",
                    src.display(),
                    dst.display()
                )
            })?;
            applied.push(rel.clone());
        }

        applied.sort();
        applied.dedup();
        Ok(applied)
    }

    /// Validate that `self.work_path` exists, is NOT a symlink, and resolves strictly inside
    /// `canon_base/.nola/sandboxes` (CoW/LayerFs) or `canon_base/.nola/worktrees` (GitWorktree).
    /// Returns `Ok(None)` if `self.work_path` does not exist.
    fn validate_removable_work_path(&self) -> Result<Option<PathBuf>, String> {
        let meta = match fs::symlink_metadata(&self.work_path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(format!(
                    "failed to stat work_path '{}': {e}",
                    self.work_path.display()
                ));
            }
        };
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to remove symlink work_path '{}'",
                self.work_path.display()
            ));
        }

        let canon_base = crate::file_pipeline::canonicalize_clean(&self.base_root).map_err(|e| {
            format!(
                "failed to canonicalize base_root '{}': {e}",
                self.base_root.display()
            )
        })?;
        let canon_work = crate::file_pipeline::canonicalize_clean(&self.work_path).map_err(|e| {
            format!(
                "failed to canonicalize work_path '{}': {e}",
                self.work_path.display()
            )
        })?;
        let container_name = match self.backend {
            IsolationBackend::CowReflink | IsolationBackend::LayerFs => "sandboxes",
            IsolationBackend::GitWorktree => "worktrees",
        };
        let expected_container = canon_base.join(".nola").join(container_name);
        let canon_container =
            crate::file_pipeline::canonicalize_clean(&expected_container).unwrap_or(expected_container);

        if canon_work == canon_base
            || canon_work == canon_container
            || !canon_work.starts_with(&canon_container)
        {
            return Err(format!(
                "refusing to remove work_path '{}' outside expected container '{}'",
                canon_work.display(),
                canon_container.display()
            ));
        }
        Ok(Some(canon_work))
    }

    /// Discard this isolated workspace and remove its sandbox/worktree directory.
    pub fn discard(&self) -> Result<(), String> {
        match self.backend {
            IsolationBackend::LayerFs => discard_layerfs(self),
            IsolationBackend::CowReflink => {
                if let Some(canon_work) = self.validate_removable_work_path()? {
                    fs::remove_dir_all(&canon_work).map_err(|e| {
                        format!(
                            "failed to remove CoW sandbox '{}': {e}",
                            canon_work.display()
                        )
                    })?;
                }
                Ok(())
            }
            IsolationBackend::GitWorktree => self.cleanup_worktree(),
        }
    }

    /// Serialized cleanup for a `GitWorktree` workspace under `repo_git_lock`.
    pub fn cleanup_worktree(&self) -> Result<(), String> {
        let repo_root = self
            .repo_root
            .as_deref()
            .unwrap_or(self.base_root.as_path());
        let lock = repo_git_lock(repo_root);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        // Validate containment up front before touching the filesystem or invoking `git worktree remove`.
        let validated_path = self.validate_removable_work_path()?;

        if let Some(ref canon_work) = validated_path {
            let work_str = canon_work.to_string_lossy().to_string();
            let _ = hidden_command("git")
                .arg("-C")
                .arg(repo_root)
                .args(["worktree", "remove", "--force", &work_str])
                .output();
        }
        let _ = hidden_command("git")
            .arg("-C")
            .arg(repo_root)
            .args(["worktree", "prune"])
            .output();
        if let Some(branch) = self.branch_name.as_deref() {
            let _ = hidden_command("git")
                .arg("-C")
                .arg(repo_root)
                .args(["branch", "-D", branch])
                .output();
        }
        if let Some(canon_work) = self.validate_removable_work_path()? {
            fs::remove_dir_all(&canon_work).map_err(|e| {
                format!(
                    "failed to remove worktree directory '{}': {e}",
                    canon_work.display()
                )
            })?;
        }
        Ok(())
    }
}

/// Walk every relative component of `rel` under `target_root`, rejecting any symlink directory
/// component and verifying that the canonical parent directory stays inside `canon_root`.
/// Returns `Ok(None)` when `create_parents` is `false` and an intermediate directory does not exist.
fn resolve_safe_target_path(
    target_root: &Path,
    canon_root: &Path,
    rel: &Path,
    create_parents: bool,
) -> Result<Option<PathBuf>, String> {
    if !is_safe_relative_path(rel) {
        return Err(format!("unsafe relative path '{}'", rel.display()));
    }
    let components: Vec<_> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part),
            Component::CurDir => None,
            _ => None,
        })
        .collect();
    if components.is_empty() {
        return Err(format!("empty relative path '{}'", rel.display()));
    }

    let mut cur = target_root.to_path_buf();
    for part in &components[..components.len() - 1] {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing to traverse symlink directory component '{}' under '{}'",
                        cur.display(),
                        target_root.display()
                    ));
                }
                if !meta.file_type().is_dir() {
                    return Err(format!(
                        "path component '{}' is not a directory",
                        cur.display()
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if create_parents {
                    fs::create_dir(&cur).map_err(|err| {
                        format!(
                            "failed to create parent directory '{}': {err}",
                            cur.display()
                        )
                    })?;
                } else {
                    return Ok(None);
                }
            }
            Err(e) => {
                return Err(format!(
                    "failed to stat parent component '{}': {e}",
                    cur.display()
                ));
            }
        }
    }

    let canon_parent = crate::file_pipeline::canonicalize_clean(&cur).map_err(|e| {
        format!(
            "failed to canonicalize target parent '{}': {e}",
            cur.display()
        )
    })?;
    if !canon_parent.starts_with(canon_root) {
        return Err(format!(
            "target parent '{}' escapes workspace root '{}'",
            canon_parent.display(),
            canon_root.display()
        ));
    }

    Ok(Some(cur.join(components[components.len() - 1])))
}

// --- Tier 1: LayerFs ---

fn find_layerfs_binary() -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(path_env) = std::env::var("PATH") {
        search_dirs.extend(std::env::split_paths(&path_env));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_path = PathBuf::from(home);
        search_dirs.push(home_path.join(".cargo/bin"));
        search_dirs.push(home_path.join(".local/bin"));
    }
    search_dirs.push(PathBuf::from("/opt/homebrew/bin"));
    search_dirs.push(PathBuf::from("/usr/local/bin"));

    let bin_name = if cfg!(windows) {
        "layerfs.exe"
    } else {
        "layerfs"
    };
    for dir in search_dirs {
        let candidate = dir.join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn acquire_layerfs(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let bin = find_layerfs_binary()
        .ok_or_else(|| "layerfs binary not found on PATH or standard install paths".to_string())?;
    let mount_path = base_root
        .join(".nola")
        .join("sandboxes")
        .join(format!("layerfs-{safe_id}"));
    if let Some(parent) = mount_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create sandboxes dir '{}': {e}", parent.display()))?;
    }

    let fork_out = hidden_command(&bin)
        .current_dir(base_root)
        .args(["branch", "fork", safe_id])
        .output()
        .map_err(|e| format!("failed to execute layerfs branch fork: {e}"))?;
    if !fork_out.status.success() {
        let stderr = String::from_utf8_lossy(&fork_out.stderr);
        let stdout = String::from_utf8_lossy(&fork_out.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(format!(
            "layerfs branch fork failed (installed layerfs may not support `branch fork`; use cow_reflink or git_worktree instead): {detail}"
        ));
    }

    let mount_out = hidden_command(&bin)
        .current_dir(base_root)
        .args([
            "workspace",
            "mount",
            safe_id,
            &mount_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| {
            let _ = hidden_command(&bin)
                .current_dir(base_root)
                .args(["branch", "delete", safe_id])
                .output();
            format!("failed to execute layerfs workspace mount: {e}")
        })?;
    if !mount_out.status.success() {
        let _ = hidden_command(&bin)
            .current_dir(base_root)
            .args(["branch", "delete", safe_id])
            .output();
        let stderr = String::from_utf8_lossy(&mount_out.stderr);
        let stdout = String::from_utf8_lossy(&mount_out.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(format!(
            "layerfs workspace mount failed (installed layerfs may not support `workspace mount`; use cow_reflink or git_worktree instead): {detail}"
        ));
    }

    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(),
        backend: IsolationBackend::LayerFs,
        base_root: base_root.to_path_buf(),
        work_path: mount_path,
        branch_name: Some(safe_id.to_string()),
        repo_root: detect_git_repo_root(base_root),
    })
}

fn discard_layerfs(ws: &IsolatedWorkspace) -> Result<(), String> {
    let bin = find_layerfs_binary().ok_or_else(|| {
        format!(
            "cannot discard LayerFs workspace '{}': layerfs binary not found on PATH or standard install paths (refusing to remove potentially mounted path '{}')",
            ws.work_id,
            ws.work_path.display()
        )
    })?;
    let output = hidden_command(&bin)
        .current_dir(&ws.base_root)
        .args([
            "workspace",
            "unmount",
            "--discard",
            &ws.work_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("failed to execute layerfs workspace unmount --discard: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(format!(
            "layerfs workspace unmount --discard failed (refusing to remove potentially mounted path '{}'): {detail}",
            ws.work_path.display()
        ));
    }
    if let Some(canon_work) = ws.validate_removable_work_path()? {
        fs::remove_dir_all(&canon_work).map_err(|e| {
            format!(
                "failed to remove unmounted LayerFs directory '{}': {e}",
                canon_work.display()
            )
        })?;
    }
    Ok(())
}

// --- Tier 2: CowReflink ---

fn acquire_cow_reflink(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let sandbox_dir = base_root.join(".nola").join("sandboxes").join(safe_id);
    if sandbox_dir.exists() {
        fs::remove_dir_all(&sandbox_dir).map_err(|e| {
            format!(
                "failed to clean existing sandbox '{}': {e}",
                sandbox_dir.display()
            )
        })?;
    }
    fs::create_dir_all(&sandbox_dir).map_err(|e| {
        format!(
            "failed to create CoW sandbox '{}': {e}",
            sandbox_dir.display()
        )
    })?;

    let copy_result = (|| -> Result<(), String> {
        let entries = fs::read_dir(base_root).map_err(|e| {
            format!(
                "failed to read base workspace '{}': {e}",
                base_root.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
            let name = entry.file_name();
            let src = entry.path();
            let dst = sandbox_dir.join(&name);

            if name == ".nola" {
                clone_nola_meta_dir(&src, &dst)?;
            } else {
                cow_clone_entry(&src, &dst)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&sandbox_dir);
        return Err(err);
    }

    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(),
        backend: IsolationBackend::CowReflink,
        base_root: base_root.to_path_buf(),
        work_path: sandbox_dir,
        branch_name: None,
        repo_root: detect_git_repo_root(base_root),
    })
}

/// Clone `.nola/` while skipping `.nola/sandboxes` and `.nola/worktrees` recursively.
fn clone_nola_meta_dir(src_nola: &Path, dst_nola: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src_nola)
        .map_err(|e| format!("failed to stat '{}': {e}", src_nola.display()))?;
    if !meta.file_type().is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst_nola)
        .map_err(|e| format!("failed to create '{}': {e}", dst_nola.display()))?;
    let entries = fs::read_dir(src_nola)
        .map_err(|e| format!("failed to read '{}': {e}", src_nola.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read .nola entry: {e}"))?;
        let name = entry.file_name();
        if name == "sandboxes" || name == "worktrees" {
            continue;
        }
        cow_clone_entry(&entry.path(), &dst_nola.join(&name))?;
    }
    Ok(())
}

fn remove_path_if_exists(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

/// Walk directories in Rust so sockets, FIFOs, and special device nodes are skipped at ALL
/// nesting depths, symlinks are preserved without dereferencing, and regular files use native
/// CoW/reflink cloning with clean partial-destination cleanup before any fallback.
fn cow_clone_entry(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("failed to stat '{}': {e}", src.display()))?;
    let ft = meta.file_type();

    if ft.is_symlink() {
        let target = fs::read_link(src)
            .map_err(|e| format!("failed to read symlink '{}': {e}", src.display()))?;
        remove_path_if_exists(dst);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, dst).map_err(|e| {
                format!(
                    "failed to recreate symlink '{}' -> '{}': {e}",
                    dst.display(),
                    target.display()
                )
            })?;
        }
        #[cfg(windows)]
        {
            let resolved_meta = fs::metadata(src).ok();
            let is_dir_target = resolved_meta.as_ref().is_some_and(|m| m.is_dir());
            let res = if is_dir_target {
                std::os::windows::fs::symlink_dir(&target, dst)
            } else {
                std::os::windows::fs::symlink_file(&target, dst)
            };
            if let Err(e) = res {
                const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
                if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) {
                    if let Some(rmeta) = resolved_meta {
                        if rmeta.is_dir() {
                            fs::create_dir_all(dst).map_err(|ce| {
                                format!("failed to create directory '{}': {ce}", dst.display())
                            })?;
                            let entries = fs::read_dir(src).map_err(|ce| {
                                format!(
                                    "failed to read symlink target dir '{}': {ce}",
                                    src.display()
                                )
                            })?;
                            for entry in entries {
                                let entry = entry.map_err(|ce| {
                                    format!("failed to read directory entry: {ce}")
                                })?;
                                cow_clone_entry(&entry.path(), &dst.join(entry.file_name()))?;
                            }
                            return Ok(());
                        } else if rmeta.is_file() {
                            return cow_clone_file(src, dst);
                        }
                    }
                }
                return Err(format!(
                    "failed to recreate symlink '{}' -> '{}': {e}",
                    dst.display(),
                    target.display()
                ));
            }
        }
        return Ok(());
    }

    if ft.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|e| format!("failed to create directory '{}': {e}", dst.display()))?;
        let entries = fs::read_dir(src)
            .map_err(|e| format!("failed to read directory '{}': {e}", src.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
            cow_clone_entry(&entry.path(), &dst.join(entry.file_name()))?;
        }
        // Restore directory permissions after populating children so read-only dirs do not block writes.
        let _ = fs::set_permissions(dst, meta.permissions());
        return Ok(());
    }

    if ft.is_file() {
        return cow_clone_file(src, dst);
    }

    // Skip sockets, FIFOs, and special device nodes at all nesting depths.
    Ok(())
}

fn cow_clone_file(src: &Path, dst: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // `cp -cp` uses APFS clonefile(2) CoW while preserving timestamps & permissions.
        let status = Command::new("cp")
            .arg("-cp")
            .arg("--")
            .arg(src)
            .arg(dst)
            .output()
            .map_err(|e| format!("failed to run cp -cp: {e}"))?;
        if status.status.success() {
            return Ok(());
        }
        // Remove any partially created destination before falling back so `cp` never nests or fails.
        remove_path_if_exists(dst);
        let fallback = Command::new("cp")
            .arg("-p")
            .arg("--")
            .arg(src)
            .arg(dst)
            .output()
            .map_err(|e| format!("failed to run cp -p fallback: {e}"))?;
        if fallback.status.success() {
            return Ok(());
        }
        remove_path_if_exists(dst);
        fs::copy(src, dst).map_err(|e| {
            let stderr = String::from_utf8_lossy(&fallback.stderr);
            format!(
                "failed to clone '{}' -> '{}': {} (fs::copy fallback: {e})",
                src.display(),
                dst.display(),
                stderr.trim()
            )
        })?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let output = Command::new("cp")
            .arg("--reflink=auto")
            .arg("-p")
            .arg("--")
            .arg(src)
            .arg(dst)
            .output()
            .map_err(|e| format!("failed to run cp --reflink=auto -p: {e}"))?;
        if output.status.success() {
            return Ok(());
        }
        remove_path_if_exists(dst);
        fs::copy(src, dst).map_err(|e| {
            let stderr = String::from_utf8_lossy(&output.stderr);
            format!(
                "failed to clone '{}' -> '{}': {} (fs::copy fallback: {e})",
                src.display(),
                dst.display(),
                stderr.trim()
            )
        })?;
        return Ok(());
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        fs::copy(src, dst).map_err(|e| {
            format!(
                "failed to copy '{}' -> '{}': {e}",
                src.display(),
                dst.display()
            )
        })?;
        Ok(())
    }
}

fn collect_cow_diff(base_root: &Path, work_path: &Path) -> Result<WorkspaceDiff, String> {
    let mut upsert = Vec::new();
    let mut delete = Vec::new();

    // 1. Walk `work_path` to detect created or modified regular files.
    let mut stack = vec![PathBuf::new()];
    while let Some(rel_dir) = stack.pop() {
        let cur_dir = if rel_dir.as_os_str().is_empty() {
            work_path.to_path_buf()
        } else {
            work_path.join(&rel_dir)
        };
        let entries = match fs::read_dir(&cur_dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let rel_path = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };

            if should_skip_diff_path(&rel_path) {
                continue;
            }

            let meta = match fs::symlink_metadata(entry.path()) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let ft = meta.file_type();
            if ft.is_dir() {
                stack.push(rel_path);
            } else if ft.is_file() {
                let base_file = base_root.join(&rel_path);
                let is_changed = match fs::symlink_metadata(&base_file) {
                    Err(_) => true,
                    Ok(base_meta) => {
                        if !base_meta.file_type().is_file() || meta.len() != base_meta.len() {
                            true
                        } else {
                            // Always compare file content when sizes match (never trust mtime equality).
                            !files_identical(&entry.path(), &base_file)?
                        }
                    }
                };
                if is_changed {
                    upsert.push(rel_path);
                }
            }
        }
    }

    // 2. Walk `base_root` to detect regular files deleted in `work_path`.
    let mut base_stack = vec![PathBuf::new()];
    while let Some(rel_dir) = base_stack.pop() {
        let cur_dir = if rel_dir.as_os_str().is_empty() {
            base_root.to_path_buf()
        } else {
            base_root.join(&rel_dir)
        };
        let entries = match fs::read_dir(&cur_dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let rel_path = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };

            if should_skip_diff_path(&rel_path) {
                continue;
            }

            let meta = match fs::symlink_metadata(entry.path()) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let ft = meta.file_type();
            if ft.is_dir() {
                base_stack.push(rel_path);
            } else if ft.is_file() {
                let work_file = work_path.join(&rel_path);
                if matches!(
                    fs::symlink_metadata(&work_file),
                    Err(e) if e.kind() == ErrorKind::NotFound
                ) {
                    delete.push(rel_path);
                }
            }
        }
    }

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
        Some(Component::Normal(first)) if first == ".nola" => matches!(
            comps.next(),
            Some(Component::Normal(second)) if second == "sandboxes" || second == "worktrees"
        ),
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
    let mut buf_a = [0u8; 8192];
    let mut buf_b = [0u8; 8192];
    loop {
        let na = read_full_or_eof(&mut fa, &mut buf_a, a)?;
        let nb = read_full_or_eof(&mut fb, &mut buf_b, b)?;
        if na != nb || buf_a[..na] != buf_b[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

// --- Tier 3: GitWorktree ---

fn detect_git_repo_root(base: &Path) -> Option<PathBuf> {
    let output = hidden_command("git")
        .arg("-C")
        .arg(base)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

fn git_has_valid_head(repo_root: &Path) -> bool {
    hidden_command("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn acquire_git_worktree(base_root: &Path, safe_id: &str) -> Result<IsolatedWorkspace, String> {
    let repo_root = detect_git_repo_root(base_root).ok_or_else(|| {
        format!(
            "cannot create Git worktree: '{}' is not inside a Git repository",
            base_root.display()
        )
    })?;
    if !git_has_valid_head(&repo_root) {
        return Err(format!(
            "cannot create Git worktree: repository '{}' has an unborn HEAD (no commits yet)",
            repo_root.display()
        ));
    }

    let worktree_dir = base_root.join(".nola").join("worktrees").join(safe_id);
    let branch_name = format!("nola-work-{safe_id}");

    let lock = repo_git_lock(&repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    if let Some(parent) = worktree_dir.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create worktrees dir '{}': {e}",
                parent.display()
            )
        })?;
    }
    if worktree_dir.exists() {
        let _ = hidden_command("git")
            .arg("-C")
            .arg(&repo_root)
            .args([
                "worktree",
                "remove",
                "--force",
                &worktree_dir.to_string_lossy(),
            ])
            .output();
        let _ = fs::remove_dir_all(&worktree_dir);
    }
    let _ = hidden_command("git")
        .arg("-C")
        .arg(&repo_root)
        .args(["worktree", "prune"])
        .output();

    // Use `-B` so a stale branch from an aborted prior run is reset cleanly instead of failing.
    let output = hidden_command("git")
        .arg("-C")
        .arg(&repo_root)
        .args([
            "worktree",
            "add",
            "-B",
            &branch_name,
            &worktree_dir.to_string_lossy(),
            "HEAD",
        ])
        .output()
        .map_err(|e| format!("failed to run git worktree add: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git worktree add failed: {}", stderr.trim()));
    }

    Ok(IsolatedWorkspace {
        work_id: safe_id.to_string(),
        backend: IsolationBackend::GitWorktree,
        base_root: base_root.to_path_buf(),
        work_path: worktree_dir,
        branch_name: Some(branch_name),
        repo_root: Some(repo_root),
    })
}

fn collect_git_worktree_diff(work_path: &Path) -> Result<WorkspaceDiff, String> {
    let output = hidden_command("git")
        .arg("-C")
        .arg(work_path)
        .args(["status", "--porcelain", "-uall", "-z"])
        .output()
        .map_err(|e| format!("failed to run git status in worktree: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git status failed: {}", stderr.trim()));
    }

    let mut upsert = Vec::new();
    let mut delete = Vec::new();
    let mut entries = output.stdout.split(|&b| b == 0);
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let path_bytes = &entry[3..];
        let is_rename = x == b'R' || y == b'R';
        let is_copy = x == b'C' || y == b'C';

        // For renames/copies (`R` or `C`), `-z` emits a second NUL-terminated original path.
        let orig_bytes = if is_rename || is_copy {
            entries.next()
        } else {
            None
        };

        if is_rename {
            if let Some(orig) = orig_bytes.and_then(|b| std::str::from_utf8(b).ok()) {
                let old_rel = PathBuf::from(orig);
                if is_safe_relative_path(&old_rel) && !should_skip_diff_path(&old_rel) {
                    delete.push(old_rel);
                }
            }
        }

        if let Ok(path_str) = std::str::from_utf8(path_bytes) {
            let rel = PathBuf::from(path_str);
            if !is_safe_relative_path(&rel) || should_skip_diff_path(&rel) {
                continue;
            }
            if is_rename || is_copy {
                if y != b'D' {
                    upsert.push(rel);
                }
            } else if x == b'D' || y == b'D' {
                delete.push(rel);
            } else {
                upsert.push(rel);
            }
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
    if trimmed.is_empty() {
        return Err(format!(
            "invalid work_id '{raw}': must produce 1..=96 safe characters"
        ));
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() || cleaned.len() > 96 {
        return Err(format!(
            "invalid work_id '{raw}': must produce 1..=96 safe characters"
        ));
    }
    if cleaned != trimmed {
        let digest = nola_types::sha256_hex(trimmed.as_bytes());
        let suffix = &digest[..8];
        let max_prefix = 96 - 1 - suffix.len();
        let prefix = if cleaned.len() > max_prefix {
            cleaned[..max_prefix].trim_end_matches('-')
        } else {
            cleaned.as_str()
        };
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
