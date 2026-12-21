// SPDX-License-Identifier: Apache-2.0
//! Authoritative Rust Core Multi-External-Agent Orchestrator:
//! - Persistent `OrchestrationRun` and `WorkItem` records in SQLite (`Store`)
//! - DAG dependency validation (`depends_on`) & `owned_paths` conflict guard
//! - Automatic Git Worktree isolation (`.nola-worktrees/<work_id>`) + `.worktreeinclude` sync
//! - Per-backend concurrency slots & quota-aware gate (`execution_backends::query_usage`)
//! - Verification & Merge Gate (`cautious` vs `allow_all`), diff inspection, followup resume,
//!   and atomic process cancellation.

pub mod tools;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_engine::BackgroundTaskSummary;
use nola_store::Store;
use nola_tools::workspace_isolation::{
    acquire_isolated_workspace, release_isolated_workspace, repo_git_lock, IsolatedWorkspace,
    IsolationBackend,
};
use nola_types::{new_id, now_ms, ExecutionTargetSpec, ExpertPeer, ModelTier};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{load_active_config, resolve_model_route, resolve_requested_model_selection};
use crate::execution_backends::{
    is_external_backend, query_usage, run_external_agent_turn, ExternalAgentStreamEvent,
};

const KIND_ORCHESTRATION_RUN: &str = "orchestration_run";
const KIND_ORCHESTRATION_WORK_ITEM: &str = "orchestration_work_item";
const DEFAULT_MAX_CONCURRENT_PER_BACKEND: usize = 16;
const MAX_QUOTA_RETRIES: u32 = 5;
const MAX_DIFF_BYTES: usize = 64 * 1024;
const MAX_VERIFY_OUTPUT_BYTES: usize = 32 * 1024;

static SCHEDULER_WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();

fn scheduler_wake() -> &'static (Mutex<u64>, Condvar) {
    SCHEDULER_WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Immediately wake any sleeping scheduler loops and `await_run` callers.
pub fn notify_scheduler() {
    let (lock, cvar) = scheduler_wake();
    let mut epoch = lock.lock().unwrap_or_else(|e| e.into_inner());
    *epoch = epoch.wrapping_add(1);
    cvar.notify_all();
}

fn current_scheduler_epoch() -> u64 {
    let (lock, _) = scheduler_wake();
    *lock.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_scheduler_wake(observed_epoch: u64, timeout: Duration) {
    let (lock, cvar) = scheduler_wake();
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *guard == observed_epoch {
        let _ = cvar.wait_timeout(guard, timeout);
    }
}

fn max_concurrent_per_backend() -> usize {
    std::env::var("NOLA_ORCHESTRATOR_MAX_PER_BACKEND")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_PER_BACKEND)
        .clamp(1, 64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergePolicy {
    Cautious,
    AllowAll,
}

impl MergePolicy {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("allow_all" | "auto" | "automatic") => Self::AllowAll,
            _ => Self::Cautious,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    Inherit,
    Worktree,
}

impl WorkspaceMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("inherit" | "readonly" | "read_only") => Self::Inherit,
            _ => Self::Worktree,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemStatus {
    Queued,
    WaitingQuota,
    Running,
    Verifying,
    ReadyToMerge,
    Completed,
    Merged,
    Discarded,
    Failed,
    Cancelled,
}

impl WorkItemStatus {
    pub fn is_dependency_satisfied(self) -> bool {
        matches!(self, Self::Completed | Self::ReadyToMerge | Self::Merged)
    }

    pub fn is_terminal_for_run(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::ReadyToMerge
                | Self::Merged
                | Self::Discarded
                | Self::Failed
                | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrchestrationRunStatus {
    Running,
    Completed,
    PartialFailed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkRoleKind {
    #[default]
    Subagent,
    Expert,
}

impl WorkRoleKind {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("expert") => Self::Expert,
            _ => Self::Subagent,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkItemSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub prompt: String,
    /// `"auto"` (resolve from `expert_id` or default `"nola"`), `"nola"` (built-in engine),
    /// or external CLI backend (`"codex"` | `"claude_code"` | `"antigravity"` | `"opencode"`).
    #[serde(default = "default_backend_auto")]
    pub backend: String,
    #[serde(default)]
    pub role_kind: WorkRoleKind,
    #[serde(default)]
    pub expert_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
    #[serde(default)]
    pub owned_paths: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub verify_cmd: Option<String>,
}

fn default_backend_auto() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestrationRun {
    pub id: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    pub title: String,
    pub workspace_root: String,
    pub merge_policy: MergePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<usize>,
    pub status: OrchestrationRunStatus,
    pub work_item_ids: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkItem {
    pub id: String,
    pub run_id: String,
    pub title: String,
    pub prompt: String,
    pub backend: String,
    #[serde(default)]
    pub role_kind: WorkRoleKind,
    #[serde(default)]
    pub expert_id: Option<String>,
    #[serde(default)]
    pub expert_name: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub workspace_mode: WorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
    #[serde(default)]
    pub owned_paths: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub verify_cmd: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub external_session_id: Option<String>,
    pub status: WorkItemStatus,
    #[serde(default)]
    pub output_summary: Option<String>,
    #[serde(default)]
    pub verify_output: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
    #[serde(default)]
    pub finished_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkDiffReport {
    pub work_id: String,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub status: WorkItemStatus,
    pub git_status: String,
    pub diff_stat: String,
    pub diff_patch: String,
    pub verify_output: Option<String>,
}

fn normalize_rel_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string()
}

fn paths_overlap(a: &str, b: &str) -> bool {
    let na = normalize_rel_path(a);
    let nb = normalize_rel_path(b);
    if na.is_empty() || nb.is_empty() {
        return true;
    }
    na == nb
        || na.starts_with(&format!("{nb}/"))
        || nb.starts_with(&format!("{na}/"))
}

/// Validate DAG dependencies (no missing references, no self-dependencies, no cycles).
pub fn validate_dag_no_cycles(items: &[WorkItem]) -> Result<Vec<String>, String> {
    let id_set: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let mut indegree: HashMap<&str, usize> = items.iter().map(|i| (i.id.as_str(), 0usize)).collect();
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();

    for item in items {
        for dep in &item.depends_on {
            if dep == &item.id {
                return Err(format!("work item '{}' cannot depend on itself", item.id));
            }
            if !id_set.contains(dep.as_str()) {
                return Err(format!(
                    "work item '{}' depends on unknown item '{}'",
                    item.id, dep
                ));
            }
            adj.entry(dep.as_str()).or_default().push(item.id.as_str());
            *indegree.entry(item.id.as_str()).or_default() += 1;
        }
    }

    let mut queue: VecDeque<&str> = indegree
        .iter()
        .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
        .collect();
    let mut order = Vec::with_capacity(items.len());
    while let Some(u) = queue.pop_front() {
        order.push(u.to_string());
        if let Some(nexts) = adj.get(u) {
            for &v in nexts {
                if let Some(deg) = indegree.get_mut(v) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(v);
                    }
                }
            }
        }
    }
    if order.len() != items.len() {
        return Err("orchestration work graph contains a dependency cycle".to_string());
    }
    Ok(order)
}

fn has_transitive_dep(
    from: &str,
    target: &str,
    dep_map: &HashMap<&str, Vec<&str>>,
) -> bool {
    let mut visited = HashSet::new();
    let mut stack = vec![from];
    while let Some(cur) = stack.pop() {
        if let Some(deps) = dep_map.get(cur) {
            for &d in deps {
                if d == target {
                    return true;
                }
                if visited.insert(d) {
                    stack.push(d);
                }
            }
        }
    }
    false
}

/// Ensure parallel `Worktree` write tasks that have no ordering edge between them
/// do not declare overlapping `owned_paths`.
pub fn validate_owned_paths_disjoint(items: &[WorkItem]) -> Result<(), String> {
    let dep_map: HashMap<&str, Vec<&str>> = items
        .iter()
        .map(|i| (i.id.as_str(), i.depends_on.iter().map(String::as_str).collect()))
        .collect();

    for i in 0..items.len() {
        if items[i].workspace_mode != WorkspaceMode::Worktree || items[i].owned_paths.is_empty() {
            continue;
        }
        for j in (i + 1)..items.len() {
            if items[j].workspace_mode != WorkspaceMode::Worktree
                || items[j].owned_paths.is_empty()
            {
                continue;
            }
            let ordered = has_transitive_dep(&items[i].id, &items[j].id, &dep_map)
                || has_transitive_dep(&items[j].id, &items[i].id, &dep_map);
            if ordered {
                continue;
            }
            for pa in &items[i].owned_paths {
                for pb in &items[j].owned_paths {
                    if paths_overlap(pa, pb) {
                        return Err(format!(
                            "parallel work items '{}' and '{}' declare overlapping owned_paths ('{}' vs '{}'); split paths or add a depends_on edge",
                            items[i].id, items[j].id, pa, pb
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Copy untracked local config entries listed in `<repo_root>/.worktreeinclude`
/// into a freshly created worktree, strictly rejecting path traversal or symlinks.
fn copy_worktree_includes(repo_root: &Path, worktree_dir: &Path) {
    let include_file = repo_root.join(".worktreeinclude");
    let Ok(raw) = fs::read_to_string(&include_file) else {
        return;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let rel = Path::new(trimmed);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            continue;
        }
        let src = repo_root.join(rel);
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let dst = worktree_dir.join(rel);
        if let Some(parent) = dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::copy(&src, &dst);
    }
}

pub fn git_command() -> Command {
    let mut cmd = Command::new("git");
    nola_modules::local_models_plugins::hide_console_window(&mut cmd);
    cmd
}

fn provision_worktree(
    repo_root: &Path,
    run_id: &str,
    work_id: &str,
) -> Result<(String, PathBuf), String> {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let run_short: String = run_id.chars().take(12).collect();
    let work_short: String = work_id.chars().take(12).collect();
    let branch = format!("nola-agent/{run_short}/{work_short}");
    let worktrees_parent = repo_root.join(".nola-worktrees");
    fs::create_dir_all(&worktrees_parent)
        .map_err(|e| format!("failed to create .nola-worktrees dir: {e}"))?;
    let worktree_dir = worktrees_parent.join(work_id);

    let out = git_command()
        .current_dir(repo_root)
        .args(["worktree", "add", "-b", &branch])
        .arg(&worktree_dir)
        .arg("HEAD")
        .output()
        .map_err(|e| format!("failed to invoke git worktree add: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git worktree add failed: {stderr}"));
    }
    copy_worktree_includes(repo_root, &worktree_dir);
    Ok((branch, worktree_dir))
}

fn is_git_workspace(dir: &Path) -> bool {
    git_command()
        .current_dir(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
}

fn provision_isolated_workspace_for_item(
    repo_root: &Path,
    run_id: &str,
    work_id: &str,
    isolation: Option<&str>,
) -> Result<(Option<String>, PathBuf, String), String> {
    let iso_lc = isolation
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    match iso_lc.as_deref() {
        Some("cow" | "reflink" | "cow_reflink") => {
            let iso = acquire_isolated_workspace(repo_root, work_id, Some(IsolationBackend::CowReflink))?;
            Ok((None, iso.work_path, "cow".to_string()))
        }
        Some("layerfs" | "layer_fs") => {
            let iso = acquire_isolated_workspace(repo_root, work_id, Some(IsolationBackend::LayerFs))?;
            Ok((None, iso.work_path, "layerfs".to_string()))
        }
        Some("auto") | None if !is_git_workspace(repo_root) => {
            let iso = acquire_isolated_workspace(repo_root, work_id, None)?;
            let label = match iso.backend {
                IsolationBackend::LayerFs => "layerfs",
                IsolationBackend::CowReflink => "cow",
                IsolationBackend::GitWorktree => "worktree",
            };
            Ok((iso.branch_name, iso.work_path, label.to_string()))
        }
        _ => {
            let (branch, dir) = provision_worktree(repo_root, run_id, work_id)?;
            Ok((Some(branch), dir, "worktree".to_string()))
        }
    }
}

fn cleanup_worktree_and_branch(repo_root: &Path, worktree_path: Option<&str>, branch: Option<&str>) {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(wt) = worktree_path {
        let _ = git_command()
            .current_dir(repo_root)
            .args(["worktree", "remove", "--force", wt])
            .output();
    }
    if let Some(br) = branch {
        let _ = git_command()
            .current_dir(repo_root)
            .args(["branch", "-D", br])
            .output();
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...\n[truncated]", &s[..end])
}

fn run_verify_command(workspace: &Path, command: &str, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use nola_tools::{shell_pipeline::BashTool, ToolContext, ToolHandler};
    let mut ctx = ToolContext::new(workspace);
    ctx.cancel = Some(cancel.clone());
    let result = BashTool.execute(&ctx, json!({"command": command, "timeout_secs": 300}));
    let data = result.payload.to_model_value();
    let output = ["stdout", "stderr"].iter().filter_map(|k| data[*k].as_str()).collect::<Vec<_>>().join("
");
    let combined = truncate_utf8(output.trim(), MAX_VERIFY_OUTPUT_BYTES);
    if result.is_error {
        Err(format!("{}\n{combined}", result.payload.ui_summary()).trim().to_owned())
    } else {
        Ok(combined)
    }
}

pub(crate) fn parse_reasoning_effort_strict(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "low" | "medium" | "high" | "max" => Ok(normalized),
        _ => Err(format!(
            "invalid reasoning_effort '{raw}'; expected one of: low, medium, high, max"
        )),
    }
}

/// Inspect a single `execution_backends::query_usage()` entry (or direct `usage_quota` object)
/// and return a quota-limit summary when `limit_reached == true` or `allowed == false`.
pub fn check_usage_entry_quota_limited(entry: &Value) -> Option<String> {
    let quota = entry
        .get("usage_quota")
        .filter(|v| !v.is_null())
        .unwrap_or(entry);
    if quota["limit_reached"].as_bool() == Some(true) || quota["allowed"].as_bool() == Some(false) {
        let summary = quota["summary"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("quota limit reached");
        return Some(summary.to_string());
    }
    None
}

fn backend_quota_limited(backend: &str, force_refresh: bool) -> Option<String> {
    let usages = query_usage(Some(backend), force_refresh);
    for u in usages {
        if let Some(summary) = check_usage_entry_quota_limited(&u) {
            return Some(format!("{backend}: {summary}"));
        }
    }
    None
}

fn format_available_alternative_backends(exhausted_backend: &str) -> String {
    let entries = query_usage(None, false);
    let mut alternatives = Vec::new();
    for entry in &entries {
        let Some(id) = entry["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if id.eq_ignore_ascii_case(exhausted_backend) {
            continue;
        }
        if entry["available"].as_bool() != Some(true) {
            continue;
        }
        if check_usage_entry_quota_limited(entry).is_some() {
            continue;
        }
        let summary = entry
            .get("usage_quota")
            .and_then(|q| q.get("summary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(s) = summary {
            alternatives.push(format!("{id} ({s})"));
        } else {
            alternatives.push(id.to_string());
        }
    }
    if alternatives.is_empty() {
        "available_external_backends=[] (no other installed external backends currently appear available)".to_string()
    } else {
        format!("available_external_backends=[{}]", alternatives.join(", "))
    }
}

const OWNER_PREFIX: &str = "orchestration_owner:";

fn persist_run(store: &Store, run: &OrchestrationRun, items: &[WorkItem]) -> Result<(), String> {
    let key = format!("{OWNER_PREFIX}{}", run.id);
    store.with_write_tx(|tx| {
        if run.status == OrchestrationRunStatus::Running {
            if tx.get_kv(&key)?.is_some() {
                return Err(nola_store::StoreError::Other("run is still active".into()));
            }
            let pid = std::process::id();
            tx.set_kv(&key, &json!({"host_worker_pid":pid, "host_worker_birth":crate::daemon::host_worker_birth(pid)}))?;
        } else {
            tx.delete_kv(&key)?;
            if tx.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &run.id)?
                .is_some_and(|r| r.status == OrchestrationRunStatus::Cancelled) {
                return Ok(());
            }
        }
        for item in items {
            tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, &item.id, item)?;
        }
        tx.put_module_record(KIND_ORCHESTRATION_RUN, &run.id, run)
    }).map_err(|e| e.to_string())
}

// A pending owner is committed with its work. A second host must not stop a live worker.
pub(crate) fn recover_interrupted_runs(store: &Store) {
    let result = store.list_kv_prefix(OWNER_PREFIX).and_then(|owners| {
        for (key, owner) in owners {
            if crate::daemon::host_worker_alive(&owner) == Some(false) {
                cancel_persisted_run(store, &key[OWNER_PREFIX.len()..], Some(&owner))?;
            }
        }
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("nola: orchestration recovery deferred: {e}");
    }
}

fn cancel_persisted_run(store: &Store, id: &str, expected: Option<&Value>)
    -> Result<Option<OrchestrationRun>, nola_store::StoreError>
{
    store.with_write_tx(|tx| {
        let key = format!("{OWNER_PREFIX}{id}");
        if expected.is_some() && tx.get_kv(&key)?.as_ref() != expected {
            return Ok(None);
        }
        let Some(mut run) = tx.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, id)? else {
            return Ok(None);
        };
        if run.status == OrchestrationRunStatus::Running {
            run.updated_at_ms = now_ms();
            run.status = OrchestrationRunStatus::Cancelled;
            for wid in &run.work_item_ids {
                let Some(mut item) = tx.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, wid)? else { continue };
                if item.run_id == id && (!item.status.is_terminal_for_run() || item.status == WorkItemStatus::WaitingQuota) {
                    item.status = WorkItemStatus::Cancelled;
                    item.updated_at_ms = run.updated_at_ms;
                    item.finished_at_ms = Some(run.updated_at_ms);
                    tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, wid, &item)?;
                }
            }
            tx.put_module_record(KIND_ORCHESTRATION_RUN, id, &run)?;
        }
        if expected.is_some() {
            tx.delete_kv(&key)?;
        }
        Ok(Some(run))
    })
}

fn persist_work_item(store: &Store, item: &WorkItem) -> Result<(), String> {
    store.with_write_tx(|tx| {
        if item.status != WorkItemStatus::Cancelled && tx
            .get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, &item.id)?
            .is_some_and(|prev| prev.status == WorkItemStatus::Cancelled) {
            return Err(nola_store::StoreError::Other("work item cancelled".into()));
        }
        tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, &item.id, item)
    }).map_err(|e| e.to_string())
}

pub struct ExternalAgentOrchestrator {
    run_cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    backend_in_flight: Mutex<HashMap<String, usize>>,
}

impl ExternalAgentOrchestrator {
    pub fn new() -> Self {
        Self {
            run_cancels: Mutex::new(HashMap::new()),
            backend_in_flight: Mutex::new(HashMap::new()),
        }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ExternalAgentOrchestrator> = OnceLock::new();
        GLOBAL.get_or_init(ExternalAgentOrchestrator::new)
    }

    fn try_acquire_backend_slot(&self, backend: &str) -> bool {
        let Ok(mut guard) = self.backend_in_flight.lock() else {
            return false;
        };
        let limit = max_concurrent_per_backend();
        let count = guard.entry(backend.to_string()).or_insert(0);
        if *count < limit {
            *count += 1;
            true
        } else {
            false
        }
    }

    fn release_backend_slot(&self, backend: &str) {
        if let Ok(mut guard) = self.backend_in_flight.lock() {
            if let Some(count) = guard.get_mut(backend) {
                *count = count.saturating_sub(1);
            }
        }
    }

    pub fn create_and_start_run(
        &'static self,
        store: &Store,
        title: String,
        conversation_id: Option<String>,
        workspace_root: PathBuf,
        merge_policy: MergePolicy,
        specs: Vec<WorkItemSpec>,
    ) -> Result<(OrchestrationRun, Vec<WorkItem>), String> {
        self.create_and_start_run_with_options(
            store,
            title,
            conversation_id,
            workspace_root,
            merge_policy,
            specs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_and_start_run_with_options(
        &'static self,
        store: &Store,
        title: String,
        conversation_id: Option<String>,
        workspace_root: PathBuf,
        merge_policy: MergePolicy,
        specs: Vec<WorkItemSpec>,
        max_concurrency: Option<usize>,
    ) -> Result<(OrchestrationRun, Vec<WorkItem>), String> {
        if specs.is_empty() {
            return Err("at least one work item is required".to_string());
        }
        let now = now_ms();
        let run_id = format!("orch_{}", &new_id()[..12]);
        let mut items = Vec::with_capacity(specs.len());
        let mut seen_ids = HashSet::new();
        for (idx, spec) in specs.into_iter().enumerate() {
            let expert_peer: Option<ExpertPeer> = spec
                .expert_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|eid| store.get_module_record("expert_peer", eid).ok().flatten());
            if spec
                .expert_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                && expert_peer.is_none()
            {
                return Err(format!(
                    "expert '{}' not found for work item",
                    spec.expert_id.as_deref().unwrap_or("")
                ));
            }
            let raw_backend = spec.backend.trim().to_ascii_lowercase();
            let backend = if raw_backend.is_empty() || raw_backend == "auto" {
                expert_peer
                    .as_ref()
                    .and_then(|p| p.execution_backend.as_deref())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "nola".to_string())
            } else {
                raw_backend
            };
            if backend != "nola" && !is_external_backend(Some(&backend)) {
                return Err(format!(
                    "unsupported execution backend '{}' (expected nola, codex, claude_code, antigravity, opencode, or dsh)",
                    backend
                ));
            }
            let role_kind = if expert_peer.is_some() {
                WorkRoleKind::Expert
            } else {
                spec.role_kind
            };
            let workspace_mode = spec.workspace_mode.unwrap_or_else(|| {
                expert_peer
                    .as_ref()
                    .and_then(|p| p.default_workspace_mode.as_deref())
                    .map(|m| WorkspaceMode::parse(Some(m)))
                    .unwrap_or(WorkspaceMode::Worktree)
            });
            let verify_cmd = spec
                .verify_cmd
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    expert_peer
                        .as_ref()
                        .and_then(|p| p.default_verify_cmd.clone())
                        .filter(|s| !s.trim().is_empty())
                });
            let model_tier = match spec
                .model_tier
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(ModelTier::parse_strict(raw)?.as_str().to_string()),
                None => None,
            };
            let reasoning_effort = match spec
                .reasoning_effort
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => Some(parse_reasoning_effort_strict(raw)?),
                None => None,
            };
            let model = spec
                .model
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    if backend == "nola" && model_tier.is_some() {
                        None
                    } else {
                        expert_peer
                            .as_ref()
                            .and_then(|p| p.model_override.clone())
                            .filter(|s| !s.trim().is_empty())
                    }
                });
            let prompt = if let Some(ref peer) = expert_peer {
                if !peer.system_prompt.trim().is_empty() {
                    format!(
                        "[Expert Role: {} ({})]\n{}\n\nTask:\n{}",
                        peer.name, peer.role, peer.system_prompt, spec.prompt
                    )
                } else {
                    spec.prompt
                }
            } else {
                spec.prompt
            };
            let item_id = spec
                .id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("work_{}_{}", idx + 1, &new_id()[..8]));
            if !seen_ids.insert(item_id.clone()) {
                return Err(format!("duplicate work item id '{item_id}'"));
            }
            items.push(WorkItem {
                id: item_id,
                run_id: run_id.clone(),
                title: if spec.title.trim().is_empty() {
                    expert_peer
                        .as_ref()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| format!("Task {}", idx + 1))
                } else {
                    spec.title.trim().to_string()
                },
                prompt,
                backend,
                role_kind,
                expert_id: expert_peer.as_ref().map(|p| p.id.clone()),
                expert_name: expert_peer.as_ref().map(|p| p.name.clone()),
                model,
                model_tier,
                reasoning_effort,
                workspace_mode,
                isolation: spec
                    .isolation
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty()),
                owned_paths: spec.owned_paths,
                depends_on: spec.depends_on,
                verify_cmd,
                branch: None,
                worktree_path: None,
                external_session_id: None,
                status: WorkItemStatus::Queued,
                output_summary: None,
                verify_output: None,
                error: None,
                created_at_ms: now,
                started_at_ms: None,
                finished_at_ms: None,
                updated_at_ms: now,
            });
        }

        validate_dag_no_cycles(&items)?;
        validate_owned_paths_disjoint(&items)?;
        // Caller IDs are local DAG references, never global storage keys or directory names.
        let ids: HashMap<_, _> = items.iter().map(|i| (i.id.clone(), format!("work_{}", new_id()))).collect();
        for item in &mut items {
            item.id = ids[&item.id].clone();
            for dep in &mut item.depends_on {
                *dep = ids[dep].clone();
            }
        }

        let run = OrchestrationRun {
            id: run_id.clone(),
            conversation_id,
            title: if title.trim().is_empty() {
                "External Agent Orchestration".to_string()
            } else {
                title.trim().to_string()
            },
            workspace_root: workspace_root.display().to_string(),
            merge_policy,
            max_concurrency: max_concurrency.map(|v| v.clamp(1, 64)),
            status: OrchestrationRunStatus::Running,
            work_item_ids: items.iter().map(|i| i.id.clone()).collect(),
            created_at_ms: now,
            updated_at_ms: now,
        };

        persist_run(store, &run, &items)?;

        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.run_cancels.lock() {
            guard.insert(run_id.clone(), Arc::clone(&cancel_flag));
        }

        let store_bg = store.clone();
        let run_id_bg = run_id.clone();
        std::thread::spawn(move || {
            self.run_scheduler_loop(store_bg, run_id_bg, cancel_flag);
        });

        Ok((run, items))
    }

    fn run_scheduler_loop(&'static self, store: Store, run_id: String, cancel: Arc<AtomicBool>) {
        struct SchedulerRunGuard {
            orch: &'static ExternalAgentOrchestrator,
            store: Store,
            run_id: String,
        }
        impl Drop for SchedulerRunGuard {
            fn drop(&mut self) {
                if let Ok(mut guard) = self.orch.run_cancels.lock() {
                    guard.remove(&self.run_id);
                }
                let owner_key = format!("{OWNER_PREFIX}{}", self.run_id);
                let _ = self.store.delete_kv(&owner_key);
                notify_scheduler();
            }
        }
        let _run_guard = SchedulerRunGuard {
            orch: self,
            store: store.clone(),
            run_id: run_id.clone(),
        };

        let mut active_workers: HashMap<String, std::thread::JoinHandle<()>> = HashMap::new();
        let mut quota_retries: HashMap<String, (u32, Instant)> = HashMap::new();

        loop {
            // Capture wakeup epoch BEFORE inspecting state to avoid lost wakeups.
            let loop_epoch = current_scheduler_epoch();

            // Reap finished worker handles.
            active_workers.retain(|_, handle| !handle.is_finished());

            let Some(mut run) = self.get_run(&store, &run_id) else {
                break;
            };
            if run.status == OrchestrationRunStatus::Cancelled {
                cancel.store(true, Ordering::Relaxed);
            }
            if cancel.load(Ordering::Relaxed) {
                if active_workers.is_empty() {
                    run.status = OrchestrationRunStatus::Cancelled;
                    run.updated_at_ms = now_ms();
                    let _ = persist_run(&store, &run, &[]);
                    notify_scheduler();
                    break;
                }
                wait_scheduler_wake(loop_epoch, Duration::from_millis(1000));
                continue;
            }

            let items = self.list_work_items_for_run(&store, &run_id);
            let status_by_id: HashMap<String, WorkItemStatus> =
                items.iter().map(|i| (i.id.clone(), i.status)).collect();
            let output_by_id: HashMap<String, String> = items
                .iter()
                .filter_map(|i| i.output_summary.as_ref().map(|s| (i.id.clone(), s.clone())))
                .collect();

            let mut spawned_any = false;
            let mut next_retry_wait: Option<Duration> = None;
            let now_inst = Instant::now();

            for mut item in items.iter().cloned() {
                if !matches!(item.status, WorkItemStatus::Queued | WorkItemStatus::WaitingQuota) {
                    continue;
                }
                // Check if any upstream dependency failed or was cancelled -> fail downstream cleanly.
                // Note: `WaitingQuota` is non-fatal while retries remain, so downstream stays queued.
                let dep_failed = item.depends_on.iter().any(|d| {
                    matches!(
                        status_by_id.get(d),
                        Some(
                            WorkItemStatus::Failed
                                | WorkItemStatus::Cancelled
                                | WorkItemStatus::Discarded
                        )
                    )
                });
                if dep_failed {
                    quota_retries.remove(&item.id);
                    item.status = WorkItemStatus::Cancelled;
                    item.error = Some("upstream dependency failed or cancelled".to_string());
                    item.finished_at_ms = Some(now_ms());
                    item.updated_at_ms = now_ms();
                    let _ = persist_work_item(&store, &item);
                    continue;
                }
                let deps_ready = item
                    .depends_on
                    .iter()
                    .all(|d| status_by_id.get(d).is_some_and(|s| s.is_dependency_satisfied()));
                if !deps_ready {
                    continue;
                }

                // If item is waiting on quota backoff, skip until its retry window arrives.
                if item.status == WorkItemStatus::WaitingQuota {
                    if let Some(&(_, retry_at)) = quota_retries.get(&item.id) {
                        if now_inst < retry_at {
                            let rem = retry_at.saturating_duration_since(now_inst);
                            next_retry_wait = Some(match next_retry_wait {
                                Some(cur) => cur.min(rem),
                                None => rem,
                            });
                            continue;
                        }
                    }
                }

                if item.backend != "nola" {
                    let force_refresh = item.status == WorkItemStatus::WaitingQuota;
                    if let Some(quota_reason) = backend_quota_limited(&item.backend, force_refresh) {
                        let attempts = quota_retries.get(&item.id).map_or(0, |&(a, _)| a) + 1;
                        if attempts > MAX_QUOTA_RETRIES {
                            let alt_summary = format_available_alternative_backends(&item.backend);
                            quota_retries.remove(&item.id);
                            item.status = WorkItemStatus::Failed;
                            item.error = Some(format!(
                                "quota limit persisted after {MAX_QUOTA_RETRIES} retries: {quota_reason}; {alt_summary}"
                            ));
                            item.finished_at_ms = Some(now_ms());
                            item.updated_at_ms = now_ms();
                            let _ = persist_work_item(&store, &item);
                        } else {
                            let backoff_secs = (2u64 << (attempts - 1).min(4)).min(60);
                            let backoff = Duration::from_secs(backoff_secs);
                            quota_retries.insert(item.id.clone(), (attempts, now_inst + backoff));
                            next_retry_wait = Some(match next_retry_wait {
                                Some(cur) => cur.min(backoff),
                                None => backoff,
                            });
                            item.status = WorkItemStatus::WaitingQuota;
                            item.error = Some(format!(
                                "{quota_reason} (retry {attempts}/{MAX_QUOTA_RETRIES} in {backoff_secs}s)"
                            ));
                            item.updated_at_ms = now_ms();
                            let _ = persist_work_item(&store, &item);
                        }
                        continue;
                    }
                }
                quota_retries.remove(&item.id);

                if let Some(run_limit) = run.max_concurrency {
                    if active_workers.len() >= run_limit {
                        break;
                    }
                }
                if !self.try_acquire_backend_slot(&item.backend) {
                    continue;
                }

                // Compose upstream handoff context if dependencies exist.
                let mut effective_prompt = item.prompt.clone();
                if !item.depends_on.is_empty() {
                    let mut handoff = String::from("Upstream completed work summaries:\n");
                    for dep_id in &item.depends_on {
                        if let Some(summary) = output_by_id.get(dep_id) {
                            handoff.push_str(&format!("- [{dep_id}]: {summary}\n"));
                        }
                    }
                    handoff.push_str("\nYour assigned task:\n");
                    handoff.push_str(&effective_prompt);
                    effective_prompt = handoff;
                }

                item.status = WorkItemStatus::Running;
                item.error = None;
                item.started_at_ms = Some(now_ms());
                item.updated_at_ms = now_ms();
                let _ = persist_work_item(&store, &item);

                let store_w = store.clone();
                let cancel_w = Arc::clone(&cancel);
                let repo_root = PathBuf::from(&run.workspace_root);
                let merge_policy = run.merge_policy;
                let item_id = item.id.clone();
                let handle = std::thread::spawn(move || {
                    struct WorkerSlotGuard {
                        orch: &'static ExternalAgentOrchestrator,
                        backend: String,
                    }
                    impl Drop for WorkerSlotGuard {
                        fn drop(&mut self) {
                            self.orch.release_backend_slot(&self.backend);
                            notify_scheduler();
                        }
                    }
                    let _slot_guard = WorkerSlotGuard {
                        orch: self,
                        backend: item.backend.clone(),
                    };
                    let panic_item_id = item.id.clone();
                    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.run_attempt(&store_w, item, &effective_prompt, &repo_root, merge_policy, &cancel_w)
                    }));
                    match unwind {
                        Ok(Ok(_)) => {}
                        Ok(Err(err)) => {
                            eprintln!("nola: orchestration persistence failed: {err}");
                        }
                        Err(payload) => {
                            let panic_msg = payload
                                .downcast_ref::<&str>()
                                .map(|s| (*s).to_string())
                                .or_else(|| payload.downcast_ref::<String>().cloned())
                                .unwrap_or_else(|| "work item thread panicked".to_string());
                            if let Some(mut failed_item) = self.get_work_item(&store_w, &panic_item_id) {
                                failed_item.status = WorkItemStatus::Failed;
                                failed_item.error = Some(format!("work item panicked: {panic_msg}"));
                                let ts = now_ms();
                                failed_item.finished_at_ms = Some(ts);
                                failed_item.updated_at_ms = ts;
                                let _ = persist_work_item(&store_w, &failed_item);
                            }
                        }
                    }
                });
                active_workers.insert(item_id, handle);
                spawned_any = true;
            }

            // Re-check terminal condition.
            let latest_items = self.list_work_items_for_run(&store, &run_id);
            let all_done = active_workers.is_empty()
                && latest_items.iter().all(|i| i.status.is_terminal_for_run());
            if all_done {
                Self::finish_run(&mut run, &latest_items, &cancel);
                let _ = persist_run(&store, &run, &[]);
                notify_scheduler();
                break;
            }

            if !spawned_any {
                let wait_dur = next_retry_wait
                    .map(|d| d.min(Duration::from_millis(1000)))
                    .unwrap_or_else(|| Duration::from_millis(1000));
                wait_scheduler_wake(loop_epoch, wait_dur);
            }
        }
    }

    fn finish_run(run: &mut OrchestrationRun, items: &[WorkItem], cancel: &AtomicBool) {
        run.status = if cancel.load(Ordering::Relaxed) {
            OrchestrationRunStatus::Cancelled
        } else if !items.iter().any(|i| matches!(i.status, WorkItemStatus::Failed | WorkItemStatus::WaitingQuota)) {
            OrchestrationRunStatus::Completed
        } else if items.iter().any(|i| i.status.is_dependency_satisfied()) {
            OrchestrationRunStatus::PartialFailed
        } else {
            OrchestrationRunStatus::Failed
        };
        run.updated_at_ms = now_ms();
    }

    fn run_attempt(
        &self, store: &Store, mut item: WorkItem, prompt: &str, root: &Path,
        merge_policy: MergePolicy, cancel: &Arc<AtomicBool>,
    ) -> Result<WorkItem, String> {
        let result = (|| {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            if item.workspace_mode == WorkspaceMode::Worktree && item.worktree_path.is_none() {
                let (branch, dir, iso_label) = provision_isolated_workspace_for_item(
                    root,
                    &item.run_id,
                    &item.id,
                    item.isolation.as_deref(),
                )?;
                item.branch = branch;
                item.worktree_path = Some(dir.display().to_string());
                item.isolation = Some(iso_label);
                item.updated_at_ms = now_ms();
                persist_work_item(store, &item)?;
            }
            let workspace_dir = item
                .worktree_path
                .as_deref()
                .map(PathBuf::from)
                .unwrap_or_else(|| root.to_path_buf());
            let mut captured_sid: Option<String> = None;
            let run_conv_id = self
                .get_run(store, &item.run_id)
                .and_then(|r| r.conversation_id);
            let run_res: Result<String, String> = if item.backend == "nola" {
                run_nola_native_work_item(
                    store,
                    run_conv_id.as_deref(),
                    &mut item,
                    prompt,
                    &workspace_dir,
                    cancel,
                )
            } else {
                run_external_agent_turn(
                    &item.backend,
                    prompt,
                    &workspace_dir,
                    item.model.as_deref(),
                    item.reasoning_effort.as_deref(),
                    item.external_session_id.as_deref(),
                    cancel,
                    |ev| {
                        if let ExternalAgentStreamEvent::SessionStarted(sid) = ev {
                            captured_sid = Some(sid);
                        }
                    },
                )
                .map(|r| r.final_text)
            };
            if let Some(sid) = captured_sid {
                item.external_session_id = Some(sid);
            }
            item.output_summary = Some(truncate_utf8(&run_res?, 4_096));
            if let Some(cmd) = &item.verify_cmd {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".to_owned());
                }
                item.status = WorkItemStatus::Verifying;
                item.updated_at_ms = now_ms();
                persist_work_item(store, &item)?;
                match run_verify_command(&workspace_dir, cmd, cancel) {
                    Ok(output) => item.verify_output = Some(output),
                    Err(error) => {
                        item.verify_output = Some(error.clone());
                        return Err(error);
                    }
                }
            }
            Ok(())
        })();
        item.error = result.err();
        item.status = if cancel.load(Ordering::Relaxed) {
            WorkItemStatus::Cancelled
        } else if item.error.is_some() {
            WorkItemStatus::Failed
        } else if item.workspace_mode == WorkspaceMode::Worktree {
            WorkItemStatus::ReadyToMerge
        } else {
            WorkItemStatus::Completed
        };
        item.updated_at_ms = now_ms();
        item.finished_at_ms = Some(item.updated_at_ms);
        persist_work_item(store, &item)?;
        if item.status == WorkItemStatus::ReadyToMerge && merge_policy == MergePolicy::AllowAll {
            match self.merge_work_branch(store, &item.id) {
                Ok(merged) => return Ok(merged),
                Err(e) => {
                    item.error = Some(e);
                    item.updated_at_ms = now_ms();
                    persist_work_item(store, &item)?;
                }
            }
        }
        if matches!(item.status, WorkItemStatus::ReadyToMerge | WorkItemStatus::Failed) {
            let run_meta = self.get_run(store, &item.run_id);
            let mut params = std::collections::BTreeMap::new();
            params.insert(
                "title".to_string(),
                run_meta
                    .as_ref()
                    .map(|r| r.title.clone())
                    .unwrap_or_else(|| item.title.clone()),
            );
            params.insert(
                "detail".to_string(),
                item.title.clone(),
            );
            let kind = if item.status == WorkItemStatus::ReadyToMerge {
                nola_modules::NotificationKind::OrchestrationReadyToMerge
            } else {
                nola_modules::NotificationKind::OrchestrationFailed
            };
            nola_modules::dispatch_notification(
                store,
                nola_modules::NotificationCandidate {
                    kind,
                    dedupe_key: format!("orch_work:{}:{}:{:?}", item.id, item.started_at_ms.unwrap_or_default(), item.status),
                    collapse_key: format!("orch:{}", item.run_id),
                    conversation_id: run_meta.and_then(|r| r.conversation_id),
                    run_id: Some(item.run_id.clone()),
                    params,
                    duration_secs: None,
                    source_tag: Some("orchestrator".to_string()),
                },
                None,
            ).map_err(|e| e.to_string())?;
        }
        Ok(item)
    }

    pub fn list_runs(&self, store: &Store) -> Vec<Value> {
        self.list_runs_for_conversation(store, None)
    }

    pub fn list_runs_for_conversation(&self, store: &Store, conversation: Option<&str>) -> Vec<Value> {
        let mut runs: Vec<OrchestrationRun> = match conversation {
            Some(id) => store.list_module_records_matching(KIND_ORCHESTRATION_RUN, "$.conversation_id", &[id]),
            None => store.list_module_records(KIND_ORCHESTRATION_RUN),
        }.unwrap_or_default();
        if runs.is_empty() { return Vec::new(); }
        runs.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        let work: Vec<WorkItem> = if conversation.is_some() {
            let ids: Vec<_> = runs.iter().map(|run| run.id.as_str()).collect();
            store.list_module_records_matching(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &ids)
        } else {
            store.list_module_records(KIND_ORCHESTRATION_WORK_ITEM)
        }.unwrap_or_default();
        let mut grouped = HashMap::<String, Vec<WorkItem>>::new();
        for item in work {
            grouped.entry(item.run_id.clone()).or_default().push(item);
        }
        runs.into_iter()
            .map(|run| {
                let mut items = grouped.remove(&run.id).unwrap_or_default();
                items.sort_by_key(|item| item.created_at_ms);
                json!({
                    "run": run,
                    "work_items": items
                })
            })
            .collect()
    }

    pub fn get_run(&self, store: &Store, run_id: &str) -> Option<OrchestrationRun> {
        store
            .get_module_record(KIND_ORCHESTRATION_RUN, run_id)
            .ok()
            .flatten()
    }

    pub fn get_work_item(&self, store: &Store, work_id: &str) -> Option<WorkItem> {
        store
            .get_module_record(KIND_ORCHESTRATION_WORK_ITEM, work_id)
            .ok()
            .flatten()
    }

    pub fn list_work_items_for_run(&self, store: &Store, run_id: &str) -> Vec<WorkItem> {
        let mut items: Vec<WorkItem> = store
            .list_module_records_matching::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &[run_id])
            .unwrap_or_default()
            .into_iter()
            .filter(|i| i.run_id == run_id)
            .collect();
        items.sort_by_key(|i| i.created_at_ms);
        items
    }

    pub fn get_run_detail(&self, store: &Store, run_id: &str) -> Option<Value> {
        let run = self.get_run(store, run_id)?;
        let items = self.list_work_items_for_run(store, run_id);
        Some(json!({
            "run": run,
            "work_items": items
        }))
    }

    pub fn await_run(
        &self,
        store: &Store,
        run_id: &str,
        timeout_secs: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(1, 600));
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("await_run cancelled".to_string());
            }
            let loop_epoch = current_scheduler_epoch();
            let Some(run) = self.get_run(store, run_id) else {
                return Err(format!("orchestration run '{run_id}' not found"));
            };
            let items = self.list_work_items_for_run(store, run_id);
            let now = Instant::now();
            if run.status != OrchestrationRunStatus::Running || now >= deadline {
                return Ok(json!({
                    "run": run,
                    "work_items": items,
                    "timed_out": run.status == OrchestrationRunStatus::Running
                }));
            }
            let remaining = deadline.saturating_duration_since(now);
            let max_slice = if cancel.is_some() {
                Duration::from_millis(200)
            } else {
                Duration::from_millis(1000)
            };
            wait_scheduler_wake(loop_epoch, remaining.min(max_slice));
        }
    }

    pub fn cancel_run(&self, store: &Store, run_id: &str) -> Result<Value, String> {
        let run = cancel_persisted_run(store, run_id, None).map_err(|e| e.to_string())?
            .ok_or_else(|| format!("orchestration run '{run_id}' not found"))?;
        if let Ok(guard) = self.run_cancels.lock() {
            if let Some(flag) = guard.get(run_id) {
                flag.store(true, Ordering::Relaxed);
            }
        }
        notify_scheduler();
        Ok(json!({"ok": true, "run": run}))
    }

    pub fn send_followup(
        &'static self,
        store: &Store,
        work_id: &str,
        followup_prompt: &str,
    ) -> Result<WorkItem, String> {
        let mut item = self
            .get_work_item(store, work_id)
            .ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if !matches!(item.status, WorkItemStatus::Failed | WorkItemStatus::Completed | WorkItemStatus::ReadyToMerge) {
            return Err("work item is not available for followup".into());
        }
        let mut run = self.get_run(store, &item.run_id).ok_or("run not found")?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut flags = self.run_cancels.lock().map_err(|e| e.to_string())?;
            if flags.contains_key(&run.id) || run.status == OrchestrationRunStatus::Running {
                return Err("run is still active".into());
            }
            if !self.try_acquire_backend_slot(&item.backend) {
                return Err("backend busy".into());
            }
            flags.insert(run.id.clone(), cancel.clone());
        }
        struct FollowupGuard {
            orch: &'static ExternalAgentOrchestrator,
            store: Store,
            run_id: String,
            backend: String,
        }
        impl Drop for FollowupGuard {
            fn drop(&mut self) {
                self.orch.release_backend_slot(&self.backend);
                if let Ok(mut flags) = self.orch.run_cancels.lock() {
                    flags.remove(&self.run_id);
                }
                let owner_key = format!("{OWNER_PREFIX}{}", self.run_id);
                let _ = self.store.delete_kv(&owner_key);
                notify_scheduler();
            }
        }
        let _followup_guard = FollowupGuard {
            orch: self,
            store: store.clone(),
            run_id: run.id.clone(),
            backend: item.backend.clone(),
        };
        let work_item_id = item.id.clone();
        let result = (|| {
            run.status = OrchestrationRunStatus::Running;
            run.updated_at_ms = now_ms();
            item.status = WorkItemStatus::Running;
            item.started_at_ms = Some(run.updated_at_ms);
            item.updated_at_ms = run.updated_at_ms;
            item.finished_at_ms = None;
            item.verify_output = None;
            item.error = None;
            item.output_summary = None;
            persist_run(store, &run, std::slice::from_ref(&item))?;
            let attempt = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.run_attempt(
                    store,
                    item,
                    followup_prompt,
                    Path::new(&run.workspace_root),
                    MergePolicy::Cautious,
                    &cancel,
                )
            })) {
                Ok(res) => res,
                Err(payload) => {
                    let panic_msg = payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "followup panicked".to_string());
                    if let Some(mut failed_item) = self.get_work_item(store, &work_item_id) {
                        failed_item.status = WorkItemStatus::Failed;
                        failed_item.error = Some(format!("work item panicked: {panic_msg}"));
                        let ts = now_ms();
                        failed_item.finished_at_ms = Some(ts);
                        failed_item.updated_at_ms = ts;
                        let _ = persist_work_item(store, &failed_item);
                    }
                    Err(format!("work item panicked: {panic_msg}"))
                }
            };
            let items = self.list_work_items_for_run(store, &run.id);
            Self::finish_run(&mut run, &items, &cancel);
            persist_run(store, &run, &[])?;
            attempt
        })();
        result
    }

    pub fn inspect_work_diff(&self, store: &Store, work_id: &str) -> Result<WorkDiffReport, String> {
        let item = self
            .get_work_item(store, work_id)
            .ok_or_else(|| format!("work item '{work_id}' not found"))?;
        let Some(ref wt_str) = item.worktree_path else {
            return Ok(WorkDiffReport {
                work_id: item.id,
                branch: item.branch,
                worktree_path: None,
                status: item.status,
                git_status: String::new(),
                diff_stat: String::new(),
                diff_patch: String::new(),
                verify_output: item.verify_output,
            });
        };
        let wt_path = Path::new(wt_str);
        // Handle non-Git CoW / LayerFS sandboxes (where branch is None).
        if item.branch.is_none() {
            let repo_root = self
                .get_run(store, &item.run_id)
                .map(|r| PathBuf::from(r.workspace_root))
                .unwrap_or_else(|| wt_path.to_path_buf());
            let backend = item
                .isolation
                .as_deref()
                .and_then(IsolationBackend::parse)
                .unwrap_or(IsolationBackend::CowReflink);
            let iso = IsolatedWorkspace {
                work_id: item.id.clone(),
                backend,
                base_root: repo_root,
                work_path: wt_path.to_path_buf(),
                branch_name: None,
                repo_root: None,
            };
            let modified = iso.collect_modified_files().unwrap_or_default();
            let status_lines: Vec<String> = modified
                .iter()
                .map(|p| format!("M {}", p.display()))
                .collect();
            let stat_summary = format!("{} file(s) modified in {:?} sandbox", modified.len(), backend);
            return Ok(WorkDiffReport {
                work_id: item.id,
                branch: None,
                worktree_path: item.worktree_path,
                status: item.status,
                git_status: status_lines.join("\n"),
                diff_stat: stat_summary,
                diff_patch: String::new(),
                verify_output: item.verify_output,
            });
        }
        // Diff against the main repo's HEAD (merge-base) so commits created by external
        // CLI agents on their isolated branch are included in review diffs.
        let base_ref = self
            .get_run(store, &item.run_id)
            .and_then(|run| {
                let out = git_command()
                    .current_dir(Path::new(&run.workspace_root))
                    .args(["rev-parse", "HEAD"])
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "HEAD".to_string());
        let status_out = git_command()
            .current_dir(wt_path)
            .args(["status", "--short"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let stat_out = git_command()
            .current_dir(wt_path)
            .args(["diff", "--stat", &base_ref])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let patch_out = git_command()
            .current_dir(wt_path)
            .args(["diff", &base_ref])
            .output()
            .map(|o| truncate_utf8(&String::from_utf8_lossy(&o.stdout), MAX_DIFF_BYTES))
            .unwrap_or_default();

        Ok(WorkDiffReport {
            work_id: item.id,
            branch: item.branch,
            worktree_path: item.worktree_path,
            status: item.status,
            git_status: status_out,
            diff_stat: stat_out,
            diff_patch: patch_out,
            verify_output: item.verify_output,
        })
    }

    pub fn merge_work_branch(&self, store: &Store, work_id: &str) -> Result<WorkItem, String> {
        static MERGE_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        let _merge_guard = MERGE_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut item = self
            .get_work_item(store, work_id)
            .ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if !matches!(
            item.status,
            WorkItemStatus::ReadyToMerge | WorkItemStatus::Completed
        ) {
            return Err(format!(
                "work item '{work_id}' is not ready to merge (status: {:?})",
                item.status
            ));
        }
        let run = self
            .get_run(store, &item.run_id)
            .ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        let wt_str = item
            .worktree_path
            .clone()
            .ok_or_else(|| "work item has no worktree path".to_string())?;
        let wt_path = Path::new(&wt_str);
        let repo_root = Path::new(&run.workspace_root);

        // Support CoW / LayerFS isolated sandboxes (which have no Git branch).
        let Some(branch) = item.branch.clone() else {
            let backend = item
                .isolation
                .as_deref()
                .and_then(IsolationBackend::parse)
                .unwrap_or(IsolationBackend::CowReflink);
            let iso = IsolatedWorkspace {
                work_id: item.id.clone(),
                backend,
                base_root: repo_root.to_path_buf(),
                work_path: wt_path.to_path_buf(),
                branch_name: None,
                repo_root: None,
            };
            iso.apply_back_to_base()?;
            let _ = release_isolated_workspace(&iso);
            item.status = WorkItemStatus::Merged;
            item.updated_at_ms = now_ms();
            persist_work_item(store, &item)?;
            return Ok(item);
        };

        // Commit any uncommitted edits in the isolated worktree onto its agent branch.
        let status_out = git_command()
            .current_dir(wt_path)
            .args(["status", "--porcelain"])
            .output()
            .map_err(|e| format!("git status failed in worktree: {e}"))?;
        if !String::from_utf8_lossy(&status_out.stdout).trim().is_empty() {
            let add_out = git_command()
                .current_dir(wt_path)
                .args(["add", "-A"])
                .output()
                .map_err(|e| format!("git add failed in worktree: {e}"))?;
            if !add_out.status.success() {
                return Err(format!(
                    "git add failed: {}",
                    String::from_utf8_lossy(&add_out.stderr).trim()
                ));
            }
            let commit_msg = format!("chore(agent): {} ({})", item.title, item.backend);
            let commit_out = git_command()
                .current_dir(wt_path)
                .args([
                    "-c",
                    "user.name=Nola Agent",
                    "-c",
                    "user.email=agent@nola.local",
                    "commit",
                    "-m",
                    &commit_msg,
                ])
                .output()
                .map_err(|e| format!("git commit failed in worktree: {e}"))?;
            if !commit_out.status.success() {
                return Err(format!(
                    "git commit failed: {}",
                    String::from_utf8_lossy(&commit_out.stderr).trim()
                ));
            }
        }

        // Merge agent branch cleanly into main workspace under the per-repo git lock.
        // Drop the lock BEFORE calling `cleanup_worktree_and_branch` (which re-acquires it)
        // to avoid self-deadlock.
        let merge_msg = format!("merge(agent): {} via {}", item.title, item.backend);
        {
            let repo_lock = repo_git_lock(repo_root);
            let _repo_guard = repo_lock.lock().unwrap_or_else(|e| e.into_inner());
            let merge_out = git_command()
                .current_dir(repo_root)
                .args([
                    "-c",
                    "user.name=Nola Agent",
                    "-c",
                    "user.email=agent@nola.local",
                    "merge",
                    "--no-ff",
                    "-m",
                    &merge_msg,
                    &branch,
                ])
                .output()
                .map_err(|e| format!("git merge failed: {e}"))?;
            if !merge_out.status.success() {
                let _ = git_command()
                    .current_dir(repo_root)
                    .args(["merge", "--abort"])
                    .output();
                let err = String::from_utf8_lossy(&merge_out.stderr).trim().to_string();
                return Err(format!(
                    "merge conflict merging branch '{branch}' (merge aborted, worktree preserved): {err}"
                ));
            }
        }

        cleanup_worktree_and_branch(repo_root, Some(&wt_str), Some(&branch));
        item.status = WorkItemStatus::Merged;
        item.updated_at_ms = now_ms();
        persist_work_item(store, &item)?;
        Ok(item)
    }

    pub fn discard_work_branch(&self, store: &Store, work_id: &str) -> Result<WorkItem, String> {
        let mut item = self
            .get_work_item(store, work_id)
            .ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if matches!(item.status, WorkItemStatus::Running | WorkItemStatus::Verifying) {
            return Err(format!(
                "cannot discard active work item '{work_id}' while {:?}; cancel the run first",
                item.status
            ));
        }
        let run = self
            .get_run(store, &item.run_id)
            .ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        if item.branch.is_none() {
            if let Some(ref wt_str) = item.worktree_path {
                let backend = item
                    .isolation
                    .as_deref()
                    .and_then(IsolationBackend::parse)
                    .unwrap_or(IsolationBackend::CowReflink);
                let iso = IsolatedWorkspace {
                    work_id: item.id.clone(),
                    backend,
                    base_root: PathBuf::from(&run.workspace_root),
                    work_path: PathBuf::from(wt_str),
                    branch_name: None,
                    repo_root: None,
                };
                let _ = release_isolated_workspace(&iso);
            }
        } else {
            cleanup_worktree_and_branch(
                Path::new(&run.workspace_root),
                item.worktree_path.as_deref(),
                item.branch.as_deref(),
            );
        }
        item.status = WorkItemStatus::Discarded;
        item.updated_at_ms = now_ms();
        persist_work_item(store, &item)?;
        Ok(item)
    }
}

/// Execute a `"nola"` built-in engine work item as a full tool-capable DAG worker
/// inside `workspace_dir` using `nola_engine::AgentEngine` + standard `ToolRegistry`
/// + OS `SandboxMode::Auto` (without recursive orchestration or interactive UI tools).
fn run_nola_native_work_item(
    store: &Store,
    conversation_id: Option<&str>,
    item: &mut WorkItem,
    prompt: &str,
    workspace_dir: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    crate::execution_backends::ensure_external_expert_runner_registered();
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let mut cfg = load_active_config(store);
    let parent_control = conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|cid| crate::runtime_state::load_conversation_control_state(store, cid));
    let mut local_parent_route = None;
    if let Some(parent_model) = parent_control
        .as_ref()
        .and_then(|c| c.model_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((conn_id, model_name)) =
            resolve_requested_model_selection(store, &cfg, parent_model)
        {
            if let Some(local) = conn_id.strip_prefix("local:") {
                if let Ok(conn) =
                    crate::model_control::routing::local_connection(store, &cfg, Some(local))
                {
                    if let Some(first) = conn.models.first() {
                        local_parent_route = Some(cfg.configured_route(&conn, &first.id));
                    }
                }
            } else {
                cfg.llm.default_model = Some(crate::config::DefaultModelSelection {
                    connection: conn_id,
                    model: model_name,
                });
            }
        }
    }
    let mut route = match local_parent_route {
        Some(r) => r,
        None => resolve_model_route(&cfg)?,
    };
    crate::config::ensure_fresh_route_credentials(store, &mut route);
    if let Some(parent_effort) = parent_control
        .as_ref()
        .and_then(|c| c.reasoning_effort.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        route.reasoning_effort = Some(parent_effort.to_string());
        if !parent_effort.eq_ignore_ascii_case("none") {
            route.capabilities.reasoning = true;
        }
    }

    let turn_policy = crate::turn_context::resolve_turn_policy(
        store,
        &cfg,
        conversation_id,
        None,
        None,
    );
    let profile = turn_policy.effective_permission_profile;
    let workspace_trusted = profile == nola_types::PermissionProfile::AllowAll;
    let network_allowed = turn_policy.network_allowed;

    let fallbacks = crate::config::fallback_resolver(&cfg);
    let base_caller: Arc<dyn nola_engine::ModelCaller> = Arc::new(
        crate::config::http_model_caller(300)
            .map_err(|e| e.to_string())?
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
            .with_fallbacks(fallbacks),
    );
    let parsed_tier = match item
        .model_tier
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(ModelTier::parse_strict(raw)?),
        None => None,
    };
    let expert_raw: Option<Value> = item
        .expert_id
        .as_deref()
        .and_then(|eid| store.get_module_record::<Value>("expert_peer", eid).ok().flatten());
    let expert_model_override = expert_raw.as_ref().and_then(|raw| {
        nola_engine::subagents::expert_model_override(raw).or_else(|| {
            raw.get("modelOverride")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
    });
    let expert_reasoning_effort = expert_raw
        .as_ref()
        .and_then(nola_engine::subagents::expert_reasoning_effort);
    let call_spec = ExecutionTargetSpec {
        execution_backend: Some("nola".to_string()),
        model_tier: parsed_tier,
        model: item.model.clone(),
        reasoning_effort: item.reasoning_effort.clone(),
    };
    let resolved_target = nola_engine::resolve_execution_target(
        &base_caller,
        store,
        &mut route,
        Some(&call_spec),
        expert_raw.as_ref(),
        expert_model_override,
        expert_reasoning_effort,
        workspace_dir,
        network_allowed,
        item.expert_id.is_none(),
    )?;
    let resolved_model = resolved_target.resolved_model.trim();
    let mut item_changed = false;
    if !resolved_model.is_empty() && item.model.as_deref() != Some(resolved_model) {
        item.model = Some(resolved_model.to_string());
        item_changed = true;
    }
    if item.reasoning_effort != resolved_target.reasoning_effort {
        item.reasoning_effort = resolved_target.reasoning_effort.clone();
        item_changed = true;
    }
    if item_changed {
        item.updated_at_ms = now_ms();
        let _ = persist_work_item(store, item);
    }
    let caller = resolved_target.caller;

    let mut reg = nola_tools::ToolRegistry::with_builtin_tools();
    // Leaf DAG worker: omit interactive user-input prompts.
    reg.unregister("request_user_input");

    let home = Some(crate::config::default_home_dir());
    let mut policy = nola_engine::EffectivePolicy::load(
        workspace_dir,
        home.as_deref(),
        workspace_trusted,
        Some(profile),
        network_allowed,
    );
    crate::web_api::apply_store_user_permission_rules(store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(
        &mut policy,
        turn_policy.enable_local_dev_tools,
    );
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        policy.apply_durable_grants(store, cid, workspace_dir);
    }
    let hooks = crate::web_api::load_configured_hooks(
        store,
        workspace_dir,
        home.as_deref(),
        workspace_trusted,
    );

    let session_id = format!("orch_work_{}", item.id);
    let resume = store.get_session(&session_id).ok().flatten().is_some();
    let mut ctx = nola_tools::ToolContext::new(workspace_dir)
        .with_session_id(session_id.clone())
        .with_cancel(Arc::clone(cancel));
    ctx.interactive_user_input = false;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = policy.profile;
    ctx.sandbox_mode = nola_tools::SandboxMode::Auto;

    let engine = nola_engine::AgentEngine::new(store.clone(), Arc::new(reg), caller)
        .with_source_delivery_check(crate::check_source_delivery);
    let run_cfg = nola_engine::AgentRunConfig {
        session_id: Some(session_id),
        resume,
        route,
        frozen_system_blocks: vec![nola_types::FrozenSystemBlock {
            id: "nola_orchestrator_worker".to_string(),
            text: format!(
                "You are a focused Nola DAG worker operating in workspace '{}'. \
                 Use your workspace tools (files, search, shell, git) to complete and verify the assigned task concisely and accurately.",
                workspace_dir.display()
            ),
        }],
        host_capabilities: nola_types::HostCapabilities {
            interactive_user_input: false,
            network_allowed,
        },
        policy,
        hooks,
        approval: None,
        max_steps: 24,
        force_tool_set: nola_engine::ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::clone(cancel),
        auto_recall_memory: false,
        inbox: None,
    };

    let res = engine
        .run(&ctx, prompt, run_cfg, |_| {})
        .map_err(|e| e.to_string())?;
    if res.cancelled || cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    if let Some(reason) = res.stop_reason {
        return Err(reason);
    }
    Ok(res.final_text)
}

/// Project persistent orchestration work items for `conversation_id` into unified
/// `ConversationSnapshot.background_tasks` entries so all 5 platforms see Subagents,
/// Experts, and External Agents in one canonical timeline.
pub fn list_background_task_summaries(
    store: &Store,
    conversation_id: &str,
) -> Vec<BackgroundTaskSummary> {
    let matching_run_ids: HashSet<String> = store
        .list_module_records_matching::<OrchestrationRun>(
            KIND_ORCHESTRATION_RUN, "$.conversation_id", &[conversation_id],
        )
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.conversation_id.as_deref() == Some(conversation_id))
        .map(|r| r.id)
        .collect();
    if matching_run_ids.is_empty() {
        return Vec::new();
    }
    let owners: Vec<_> = matching_run_ids.iter().map(String::as_str).collect();
    store
        .list_module_records_matching::<WorkItem>(
            KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &owners,
        )
        .unwrap_or_default()
        .into_iter()
        .filter(|item| matching_run_ids.contains(&item.run_id))
        .map(|item| {
            let kind = match (item.role_kind, item.backend.as_str()) {
                (WorkRoleKind::Expert, _) => "expert",
                (WorkRoleKind::Subagent, "nola") => "subagent",
                (WorkRoleKind::Subagent, _) => "external_agent",
            }
            .to_string();
            let role = item
                .expert_name
                .clone()
                .unwrap_or_else(|| item.backend.clone());
            let status = match item.status {
                WorkItemStatus::Queued | WorkItemStatus::WaitingQuota => "queued",
                WorkItemStatus::Running | WorkItemStatus::Verifying => "running",
                WorkItemStatus::ReadyToMerge | WorkItemStatus::Completed | WorkItemStatus::Merged => {
                    "completed"
                }
                WorkItemStatus::Discarded | WorkItemStatus::Cancelled => "cancelled",
                WorkItemStatus::Failed => "failed",
            }
            .to_string();
            let summary = item
                .error
                .clone()
                .or_else(|| item.output_summary.clone())
                .map(|s| s.chars().take(240).collect());
            BackgroundTaskSummary {
                id: item.id,
                title: item.title,
                role,
                status,
                kind,
                summary,
                active_tool: Some(item.backend.clone()),
                steps: 1,
                parent_task_id: Some(item.run_id),
                child_session_id: item.external_session_id,
                worktree_path: item.worktree_path,
                branch: item.branch,
                execution_backend: Some(item.backend),
                resolved_model: item.model,
                reasoning_effort: item.reasoning_effort,
                updated_at_ms: item.updated_at_ms,
            }
        })
        .collect()
}

/// Helper to summarize active orchestration work items into structured JSON for API/tools.
pub fn summarize_work_items_by_backend(items: &[WorkItem]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in items {
        *counts.entry(item.backend.clone()).or_insert(0) += 1;
    }
    counts
}
