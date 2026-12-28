// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Rust Core Multi-External-Agent Orchestrator.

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
const OWNER_PREFIX: &str = "orchestration_owner:";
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
    *scheduler_wake().0.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_scheduler_wake(observed_epoch: u64, timeout: Duration) {
    let (lock, cvar) = scheduler_wake();
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *guard == observed_epoch { let _ = cvar.wait_timeout(guard, timeout); }
}

fn max_concurrent_per_backend() -> usize {
    std::env::var("NOLA_ORCHESTRATOR_MAX_PER_BACKEND").ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_PER_BACKEND).clamp(1, 64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergePolicy { Cautious, AllowAll }

impl MergePolicy {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("allow_all" | "auto" | "automatic") => Self::AllowAll,
            _ => Self::Cautious,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode { Inherit, Worktree }

impl WorkspaceMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("inherit" | "readonly" | "read_only") => Self::Inherit,
            _ => Self::Worktree,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemStatus {
    Queued, WaitingQuota, Running, Verifying, ReadyToMerge,
    Completed, Merged, Discarded, Failed, Cancelled,
}

impl WorkItemStatus {
    pub fn is_dependency_satisfied(self) -> bool {
        matches!(self, Self::Completed | Self::ReadyToMerge | Self::Merged)
    }

    pub fn is_terminal_for_run(self) -> bool {
        matches!(self, Self::Completed | Self::ReadyToMerge | Self::Merged | Self::Discarded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrchestrationRunStatus { Running, Completed, PartialFailed, Failed, Cancelled }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkRoleKind { #[default] Subagent, Expert }

impl WorkRoleKind {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("expert") => Self::Expert,
            _ => Self::Subagent,
        }
    }
}

fn default_backend_auto() -> String { "auto".to_string() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkItemSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub prompt: String,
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
    raw.trim().replace('\\', "/").trim_start_matches("./").trim_matches('/').to_string()
}

fn paths_overlap(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize_rel_path(a), normalize_rel_path(b));
    na.is_empty() || nb.is_empty() || na == nb || na.starts_with(&format!("{nb}/")) || nb.starts_with(&format!("{na}/"))
}

pub fn validate_dag_no_cycles(items: &[WorkItem]) -> Result<Vec<String>, String> {
    let id_set: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let mut indegree: HashMap<&str, usize> = items.iter().map(|i| (i.id.as_str(), 0)).collect();
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for item in items {
        for dep in &item.depends_on {
            if dep == &item.id { return Err(format!("work item '{}' cannot depend on itself", item.id)); }
            if !id_set.contains(dep.as_str()) { return Err(format!("work item '{}' depends on unknown item '{}'", item.id, dep)); }
            adj.entry(dep.as_str()).or_default().push(item.id.as_str());
            *indegree.entry(item.id.as_str()).or_default() += 1;
        }
    }
    let mut queue: VecDeque<&str> = indegree.iter().filter_map(|(&id, &deg)| (deg == 0).then_some(id)).collect();
    let mut order = Vec::with_capacity(items.len());
    while let Some(u) = queue.pop_front() {
        order.push(u.to_string());
        for &v in adj.get(u).into_iter().flatten() {
            if let Some(deg) = indegree.get_mut(v) {
                *deg -= 1;
                if *deg == 0 { queue.push_back(v); }
            }
        }
    }
    if order.len() != items.len() { return Err("orchestration work graph contains a dependency cycle".into()); }
    Ok(order)
}

fn has_transitive_dep(from: &str, target: &str, dep_map: &HashMap<&str, Vec<&str>>) -> bool {
    let (mut visited, mut stack) = (HashSet::new(), vec![from]);
    while let Some(cur) = stack.pop() {
        for &d in dep_map.get(cur).into_iter().flatten() {
            if d == target { return true; }
            if visited.insert(d) { stack.push(d); }
        }
    }
    false
}

pub fn validate_owned_paths_disjoint(items: &[WorkItem]) -> Result<(), String> {
    let dep_map: HashMap<&str, Vec<&str>> = items.iter().map(|i| (i.id.as_str(), i.depends_on.iter().map(String::as_str).collect())).collect();
    for i in 0..items.len() {
        if items[i].workspace_mode != WorkspaceMode::Worktree || items[i].owned_paths.is_empty() { continue; }
        for j in (i + 1)..items.len() {
            if items[j].workspace_mode != WorkspaceMode::Worktree || items[j].owned_paths.is_empty() { continue; }
            if has_transitive_dep(&items[i].id, &items[j].id, &dep_map) || has_transitive_dep(&items[j].id, &items[i].id, &dep_map) {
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

fn copy_worktree_includes(repo_root: &Path, worktree_dir: &Path) {
    let Ok(raw) = fs::read_to_string(repo_root.join(".worktreeinclude")) else { return };
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let rel = Path::new(line);
        if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
            continue;
        }
        let src = repo_root.join(rel);
        if !fs::symlink_metadata(&src).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file()) { continue; }
        let dst = worktree_dir.join(rel);
        if let Some(parent) = dst.parent() { let _ = fs::create_dir_all(parent); }
        let _ = fs::copy(&src, &dst);
    }
}

pub fn git_command() -> Command {
    let mut cmd = Command::new("git");
    nola_modules::local_models_plugins::hide_console_window(&mut cmd);
    cmd
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    git_command().current_dir(dir).args(args).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn non_git_sandbox(item: &WorkItem, base_root: PathBuf, work_path: PathBuf) -> IsolatedWorkspace {
    IsolatedWorkspace {
        work_id: item.id.clone(),
        backend: item.isolation.as_deref().and_then(IsolationBackend::parse).unwrap_or(IsolationBackend::CowReflink),
        base_root, work_path, branch_name: None, repo_root: None,
    }
}

fn provision_worktree(repo_root: &Path, run_id: &str, work_id: &str) -> Result<(String, PathBuf), String> {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let branch = format!("nola-agent/{}/{}", run_id.chars().take(12).collect::<String>(), work_id.chars().take(12).collect::<String>());
    let worktrees_parent = repo_root.join(".nola-worktrees");
    fs::create_dir_all(&worktrees_parent).map_err(|e| format!("failed to create .nola-worktrees dir: {e}"))?;
    let worktree_dir = worktrees_parent.join(work_id);
    let out = git_command().current_dir(repo_root).args(["worktree", "add", "-b", &branch]).arg(&worktree_dir).arg("HEAD")
        .output().map_err(|e| format!("failed to invoke git worktree add: {e}"))?;
    if !out.status.success() {
        return Err(format!("git worktree add failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    copy_worktree_includes(repo_root, &worktree_dir);
    Ok((branch, worktree_dir))
}

fn is_git_workspace(dir: &Path) -> bool {
    git_command().current_dir(dir).args(["rev-parse", "--is-inside-work-tree"]).output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
}

fn provision_isolated_workspace_for_item(
    repo_root: &Path, run_id: &str, work_id: &str, isolation: Option<&str>,
) -> Result<(Option<String>, PathBuf, String), String> {
    match isolation.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).as_deref() {
        Some("cow" | "reflink" | "cow_reflink") => {
            let iso = acquire_isolated_workspace(repo_root, work_id, Some(IsolationBackend::CowReflink))?;
            Ok((None, iso.work_path, "cow".into()))
        }
        Some("layerfs" | "layer_fs") => {
            let iso = acquire_isolated_workspace(repo_root, work_id, Some(IsolationBackend::LayerFs))?;
            Ok((None, iso.work_path, "layerfs".into()))
        }
        Some("auto") | None if !is_git_workspace(repo_root) => {
            let iso = acquire_isolated_workspace(repo_root, work_id, None)?;
            let label = match iso.backend {
                IsolationBackend::LayerFs => "layerfs",
                IsolationBackend::CowReflink => "cow",
                IsolationBackend::GitWorktree => "worktree",
            };
            Ok((iso.branch_name, iso.work_path, label.into()))
        }
        _ => {
            let (branch, dir) = provision_worktree(repo_root, run_id, work_id)?;
            Ok((Some(branch), dir, "worktree".into()))
        }
    }
}

fn cleanup_worktree_and_branch(repo_root: &Path, worktree_path: Option<&str>, branch: Option<&str>) {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(wt) = worktree_path { let _ = git_command().current_dir(repo_root).args(["worktree", "remove", "--force", wt]).output(); }
    if let Some(br) = branch { let _ = git_command().current_dir(repo_root).args(["branch", "-D", br]).output(); }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes { return s.to_string(); }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    format!("{}...\n[truncated]", &s[..end])
}

fn run_verify_command(
    store: &Store,
    workspace: &Path,
    command: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    use nola_tools::{shell_pipeline::BashTool, ToolContext, ToolHandler};
    let args = json!({"command": command, "timeout_secs": 300});
    let cfg = crate::config::load_active_config(store);
    let turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, None, None, None);
    let policy = crate::turn_context::hydrate_effective_policy(
        store,
        workspace,
        None,
        &turn_policy,
        turn_policy.network_allowed,
        false,
    );
    let decision = policy.evaluate(&BashTool.spec(), &args, workspace);
    match decision.action {
        nola_types::PermissionAction::Allow => {}
        nola_types::PermissionAction::Deny => {
            return Err(format!("verify_cmd denied by permission policy: {}", decision.reason));
        }
        nola_types::PermissionAction::Ask => {
            return Err(format!(
                "verify_cmd requires approval under current permission policy: {}",
                decision.reason
            ));
        }
    }
    let mut ctx = ToolContext::new(workspace);
    ctx.cancel = Some(cancel.clone());
    ctx.network_allowed = turn_policy.network_allowed;
    ctx.permission_profile = policy.profile;
    ctx.sandbox_mode = nola_tools::SandboxMode::from_env();
    let result = BashTool.execute(&ctx, args);
    let data = result.payload.to_model_value();
    let output = ["stdout", "stderr"].iter().filter_map(|k| data[*k].as_str()).collect::<Vec<_>>().join("\n");
    let combined = truncate_utf8(output.trim(), MAX_VERIFY_OUTPUT_BYTES);
    if result.is_error { Err(format!("{}\n{combined}", result.payload.ui_summary()).trim().to_owned()) } else { Ok(combined) }
}

pub(crate) fn parse_reasoning_effort_strict(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "low" | "medium" | "high" | "max" => Ok(normalized),
        _ => Err(format!("invalid reasoning_effort '{raw}'; expected one of: low, medium, high, max")),
    }
}

pub fn check_usage_entry_quota_limited(entry: &Value) -> Option<String> {
    let quota = entry.get("usage_quota").filter(|v| !v.is_null()).unwrap_or(entry);
    if quota["limit_reached"].as_bool() == Some(true) || quota["allowed"].as_bool() == Some(false) {
        return Some(quota["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("quota limit reached").to_string());
    }
    None
}

fn backend_quota_limited(backend: &str, force_refresh: bool) -> Option<String> {
    query_usage(Some(backend), force_refresh).into_iter()
        .find_map(|u| check_usage_entry_quota_limited(&u).map(|s| format!("{backend}: {s}")))
}

fn format_available_alternative_backends(exhausted_backend: &str) -> String {
    let alternatives: Vec<String> = query_usage(None, false).iter().filter_map(|entry| {
        let id = entry["id"].as_str().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(exhausted_backend))?;
        if entry["available"].as_bool() != Some(true) || check_usage_entry_quota_limited(entry).is_some() { return None; }
        let summary = entry.pointer("/usage_quota/summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        Some(summary.map_or_else(|| id.to_string(), |s| format!("{id} ({s})")))
    }).collect();
    if alternatives.is_empty() {
        "available_external_backends=[] (no other installed external backends currently appear available)".into()
    } else {
        format!("available_external_backends=[{}]", alternatives.join(", "))
    }
}

fn persist_run(store: &Store, run: &OrchestrationRun, items: &[WorkItem]) -> Result<(), String> {
    let key = format!("{OWNER_PREFIX}{}", run.id);
    store.with_write_tx(|tx| {
        if run.status == OrchestrationRunStatus::Running {
            if tx.get_kv(&key)?.is_some() { return Err(nola_store::StoreError::Other("run is still active".into())); }
            let pid = std::process::id();
            tx.set_kv(&key, &json!({"host_worker_pid": pid, "host_worker_birth": crate::daemon::host_worker_birth(pid)}))?;
        } else {
            tx.delete_kv(&key)?;
            if tx.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &run.id)?
                .is_some_and(|r| r.status == OrchestrationRunStatus::Cancelled)
            {
                return Ok(());
            }
        }
        for item in items { tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, &item.id, item)?; }
        tx.put_module_record(KIND_ORCHESTRATION_RUN, &run.id, run)
    }).map_err(|e| e.to_string())
}

pub(crate) fn recover_interrupted_runs(store: &Store) {
    let res = store.list_kv_prefix(OWNER_PREFIX).and_then(|owners| {
        for (key, owner) in owners {
            if crate::daemon::host_worker_alive(&owner) == Some(false) {
                cancel_persisted_run(store, &key[OWNER_PREFIX.len()..], Some(&owner))?;
            }
        }
        Ok(())
    });
    if let Err(e) = res { eprintln!("nola: orchestration recovery deferred: {e}"); }
}

fn cancel_persisted_run(store: &Store, id: &str, expected: Option<&Value>) -> Result<Option<OrchestrationRun>, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        let key = format!("{OWNER_PREFIX}{id}");
        if expected.is_some() && tx.get_kv(&key)?.as_ref() != expected { return Ok(None); }
        let Some(mut run) = tx.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, id)? else { return Ok(None) };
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
        if expected.is_some() { tx.delete_kv(&key)?; }
        Ok(Some(run))
    })
}

fn persist_work_item(store: &Store, item: &WorkItem) -> Result<(), String> {
    store.with_write_tx(|tx| {
        if item.status != WorkItemStatus::Cancelled
            && tx.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, &item.id)?
                .is_some_and(|prev| prev.status == WorkItemStatus::Cancelled)
        {
            return Err(nola_store::StoreError::Other("work item cancelled".into()));
        }
        tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, &item.id, item)
    }).map_err(|e| e.to_string())
}

fn panic_payload_message(payload: Box<dyn std::any::Any + Send>, default_msg: &str) -> String {
    payload.downcast_ref::<&str>().map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| default_msg.to_string())
}

pub struct ExternalAgentOrchestrator {
    run_cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    backend_in_flight: Mutex<HashMap<String, usize>>,
}

impl ExternalAgentOrchestrator {
    pub fn new() -> Self {
        Self { run_cancels: Mutex::new(HashMap::new()), backend_in_flight: Mutex::new(HashMap::new()) }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ExternalAgentOrchestrator> = OnceLock::new();
        GLOBAL.get_or_init(ExternalAgentOrchestrator::new)
    }

    fn try_acquire_backend_slot(&self, backend: &str) -> bool {
        let Ok(mut guard) = self.backend_in_flight.lock() else { return false };
        let count = guard.entry(backend.to_string()).or_insert(0);
        if *count < max_concurrent_per_backend() { *count += 1; true } else { false }
    }

    fn release_backend_slot(&self, backend: &str) {
        if let Ok(mut guard) = self.backend_in_flight.lock() {
            if let Some(count) = guard.get_mut(backend) { *count = count.saturating_sub(1); }
        }
    }

    fn mark_item_panicked(&self, store: &Store, work_id: &str, msg: &str) {
        if let Some(mut item) = self.get_work_item(store, work_id) {
            let ts = now_ms();
            item.status = WorkItemStatus::Failed;
            item.error = Some(format!("work item panicked: {msg}"));
            item.finished_at_ms = Some(ts);
            item.updated_at_ms = ts;
            let _ = persist_work_item(store, &item);
        }
    }

    pub fn create_and_start_run(
        &'static self, store: &Store, title: String, conversation_id: Option<String>,
        workspace_root: PathBuf, merge_policy: MergePolicy, specs: Vec<WorkItemSpec>,
    ) -> Result<(OrchestrationRun, Vec<WorkItem>), String> {
        self.create_and_start_run_with_options(store, title, conversation_id, workspace_root, merge_policy, specs, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_and_start_run_with_options(
        &'static self, store: &Store, title: String, conversation_id: Option<String>,
        workspace_root: PathBuf, merge_policy: MergePolicy, specs: Vec<WorkItemSpec>, max_concurrency: Option<usize>,
    ) -> Result<(OrchestrationRun, Vec<WorkItem>), String> {
        if specs.is_empty() { return Err("at least one work item is required".into()); }
        let now = now_ms();
        let run_id = format!("orch_{}", &new_id()[..12]);
        let (mut items, mut seen_ids) = (Vec::with_capacity(specs.len()), HashSet::new());

        for (idx, spec) in specs.into_iter().enumerate() {
            let expert_id_trimmed = spec.expert_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let expert_peer: Option<ExpertPeer> = if let Some(eid) = expert_id_trimmed {
                let _callable = nola_engine::subagents::find_callable_expert(store, eid)
                    .map_err(|e| format!("expert '{eid}' is not callable: {e}"))?;
                let peer: ExpertPeer = store
                    .get_module_record("expert_peer", eid)
                    .ok()
                    .flatten()
                    .ok_or_else(|| format!("expert '{eid}' not found for work item"))?;
                Some(peer)
            } else {
                None
            };
            let raw_backend = spec.backend.trim().to_ascii_lowercase();
            let backend = if raw_backend.is_empty() || raw_backend == "auto" {
                expert_peer.as_ref().and_then(|p| p.execution_backend.as_deref())
                    .map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| "nola".into())
            } else {
                raw_backend
            };
            if backend != "nola" && !is_external_backend(Some(&backend)) {
                let allowed = std::iter::once("nola")
                    .chain(nola_types::SUPPORTED_EXTERNAL_AGENTS.iter().map(|s| s.canonical_id))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("unsupported execution backend '{backend}' (expected one of: {allowed})"));
            }
            let model_tier = spec.model_tier.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .map(|r| ModelTier::parse_strict(r).map(|t| t.as_str().to_string())).transpose()?;
            let reasoning_effort = spec.reasoning_effort.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .map(parse_reasoning_effort_strict).transpose()?;
            let model = spec.model.filter(|s| !s.trim().is_empty()).or_else(|| {
                (!(backend == "nola" && model_tier.is_some()))
                    .then(|| expert_peer.as_ref().and_then(|p| p.model_override.clone()).filter(|s| !s.trim().is_empty()))
                    .flatten()
            });
            let prompt = match &expert_peer {
                Some(peer) if !peer.system_prompt.trim().is_empty() => format!("[Expert Role: {} ({})]\n{}\n\nTask:\n{}", peer.name, peer.role, peer.system_prompt, spec.prompt),
                _ => spec.prompt,
            };
            let item_id = spec.id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("work_{}_{}", idx + 1, &new_id()[..8]));
            if !seen_ids.insert(item_id.clone()) { return Err(format!("duplicate work item id '{item_id}'")); }

            items.push(WorkItem {
                id: item_id, run_id: run_id.clone(),
                title: if spec.title.trim().is_empty() {
                    expert_peer.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| format!("Task {}", idx + 1))
                } else { spec.title.trim().to_string() },
                prompt, backend,
                role_kind: if expert_peer.is_some() { WorkRoleKind::Expert } else { spec.role_kind },
                expert_id: expert_peer.as_ref().map(|p| p.id.clone()),
                expert_name: expert_peer.as_ref().map(|p| p.name.clone()),
                model, model_tier, reasoning_effort,
                workspace_mode: spec.workspace_mode.unwrap_or_else(|| {
                    expert_peer.as_ref().and_then(|p| p.default_workspace_mode.as_deref())
                        .map(|m| WorkspaceMode::parse(Some(m))).unwrap_or(WorkspaceMode::Worktree)
                }),
                isolation: spec.isolation.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()),
                owned_paths: spec.owned_paths, depends_on: spec.depends_on,
                verify_cmd: spec.verify_cmd.filter(|s| !s.trim().is_empty())
                    .or_else(|| expert_peer.as_ref().and_then(|p| p.default_verify_cmd.clone()).filter(|s| !s.trim().is_empty())),
                branch: None, worktree_path: None, external_session_id: None,
                status: WorkItemStatus::Queued, output_summary: None, verify_output: None, error: None,
                created_at_ms: now, started_at_ms: None, finished_at_ms: None, updated_at_ms: now,
            });
        }

        validate_dag_no_cycles(&items)?;
        validate_owned_paths_disjoint(&items)?;
        let ids: HashMap<_, _> = items.iter().map(|i| (i.id.clone(), format!("work_{}", new_id()))).collect();
        for item in &mut items {
            item.id = ids[&item.id].clone();
            for dep in &mut item.depends_on { *dep = ids[dep].clone(); }
        }

        let run = OrchestrationRun {
            id: run_id.clone(), conversation_id,
            title: if title.trim().is_empty() { "External Agent Orchestration".into() } else { title.trim().to_string() },
            workspace_root: workspace_root.display().to_string(), merge_policy,
            max_concurrency: max_concurrency.map(|v| v.clamp(1, 64)),
            status: OrchestrationRunStatus::Running,
            work_item_ids: items.iter().map(|i| i.id.clone()).collect(),
            created_at_ms: now, updated_at_ms: now,
        };
        persist_run(store, &run, &items)?;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.run_cancels.lock() { guard.insert(run_id.clone(), Arc::clone(&cancel_flag)); }
        let (store_bg, run_id_bg) = (store.clone(), run_id);
        std::thread::spawn(move || self.run_scheduler_loop(store_bg, run_id_bg, cancel_flag));
        Ok((run, items))
    }

    fn run_scheduler_loop(&'static self, store: Store, run_id: String, cancel: Arc<AtomicBool>) {
        struct RunGuard { orch: &'static ExternalAgentOrchestrator, store: Store, run_id: String }
        impl Drop for RunGuard {
            fn drop(&mut self) {
                if let Ok(mut g) = self.orch.run_cancels.lock() { g.remove(&self.run_id); }
                let _ = self.store.delete_kv(&format!("{OWNER_PREFIX}{}", self.run_id));
                notify_scheduler();
            }
        }
        let _run_guard = RunGuard { orch: self, store: store.clone(), run_id: run_id.clone() };
        let mut active_workers: HashMap<String, std::thread::JoinHandle<()>> = HashMap::new();
        let mut quota_retries: HashMap<String, (u32, Instant)> = HashMap::new();

        loop {
            let loop_epoch = current_scheduler_epoch();
            active_workers.retain(|_, h| !h.is_finished());
            let Some(mut run) = self.get_run(&store, &run_id) else { break };
            if run.status == OrchestrationRunStatus::Cancelled { cancel.store(true, Ordering::Relaxed); }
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
            let status_by_id: HashMap<&str, WorkItemStatus> = items.iter().map(|i| (i.id.as_str(), i.status)).collect();
            let output_by_id: HashMap<&str, &str> = items.iter().filter_map(|i| i.output_summary.as_deref().map(|s| (i.id.as_str(), s))).collect();
            let (mut spawned_any, mut next_retry_wait, now_inst) = (false, None::<Duration>, Instant::now());

            for mut item in items.iter().cloned() {
                if !matches!(item.status, WorkItemStatus::Queued | WorkItemStatus::WaitingQuota) { continue; }
                if item.depends_on.iter().any(|d| matches!(status_by_id.get(d.as_str()), Some(WorkItemStatus::Failed | WorkItemStatus::Cancelled | WorkItemStatus::Discarded))) {
                    quota_retries.remove(&item.id);
                    let ts = now_ms();
                    item.status = WorkItemStatus::Cancelled;
                    item.error = Some("upstream dependency failed or cancelled".into());
                    item.finished_at_ms = Some(ts);
                    item.updated_at_ms = ts;
                    let _ = persist_work_item(&store, &item);
                    continue;
                }
                if !item.depends_on.iter().all(|d| status_by_id.get(d.as_str()).is_some_and(|s| s.is_dependency_satisfied())) {
                    continue;
                }
                if item.status == WorkItemStatus::WaitingQuota {
                    if let Some(&(_, retry_at)) = quota_retries.get(&item.id) {
                        if now_inst < retry_at {
                            let rem = retry_at.saturating_duration_since(now_inst);
                            next_retry_wait = Some(next_retry_wait.map_or(rem, |c| c.min(rem)));
                            continue;
                        }
                    }
                }
                if item.backend != "nola" {
                    if let Some(reason) = backend_quota_limited(&item.backend, item.status == WorkItemStatus::WaitingQuota) {
                        let attempts = quota_retries.get(&item.id).map_or(0, |&(a, _)| a) + 1;
                        let ts = now_ms();
                        if attempts > MAX_QUOTA_RETRIES {
                            quota_retries.remove(&item.id);
                            item.status = WorkItemStatus::Failed;
                            item.error = Some(format!("quota limit persisted after {MAX_QUOTA_RETRIES} retries: {reason}; {}", format_available_alternative_backends(&item.backend)));
                            item.finished_at_ms = Some(ts);
                        } else {
                            let secs = (2u64 << (attempts - 1).min(4)).min(60);
                            let backoff = Duration::from_secs(secs);
                            quota_retries.insert(item.id.clone(), (attempts, now_inst + backoff));
                            next_retry_wait = Some(next_retry_wait.map_or(backoff, |c| c.min(backoff)));
                            item.status = WorkItemStatus::WaitingQuota;
                            item.error = Some(format!("{reason} (retry {attempts}/{MAX_QUOTA_RETRIES} in {secs}s)"));
                        }
                        item.updated_at_ms = ts;
                        let _ = persist_work_item(&store, &item);
                        continue;
                    }
                }
                quota_retries.remove(&item.id);
                if run.max_concurrency.is_some_and(|limit| active_workers.len() >= limit) { break; }
                if !self.try_acquire_backend_slot(&item.backend) { continue; }

                let effective_prompt = if item.depends_on.is_empty() {
                    item.prompt.clone()
                } else {
                    let mut handoff = String::from("Upstream completed work summaries:\n");
                    for dep_id in &item.depends_on {
                        if let Some(summary) = output_by_id.get(dep_id.as_str()) {
                            handoff.push_str(&format!("- [{dep_id}]: {summary}\n"));
                        }
                    }
                    format!("{handoff}\nYour assigned task:\n{}", item.prompt)
                };
                let ts = now_ms();
                item.status = WorkItemStatus::Running;
                item.error = None;
                item.started_at_ms = Some(ts);
                item.updated_at_ms = ts;
                let _ = persist_work_item(&store, &item);

                let (store_w, cancel_w, repo_root, merge_policy, item_id) =
                    (store.clone(), Arc::clone(&cancel), PathBuf::from(&run.workspace_root), run.merge_policy, item.id.clone());
                let handle = std::thread::spawn(move || {
                    struct SlotGuard { orch: &'static ExternalAgentOrchestrator, backend: String }
                    impl Drop for SlotGuard {
                        fn drop(&mut self) { self.orch.release_backend_slot(&self.backend); notify_scheduler(); }
                    }
                    let _slot = SlotGuard { orch: self, backend: item.backend.clone() };
                    let wid = item.id.clone();
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.run_attempt(&store_w, item, &effective_prompt, &repo_root, merge_policy, &cancel_w)
                    })) {
                        Ok(Ok(_)) => {}
                        Ok(Err(err)) => eprintln!("nola: orchestration persistence failed: {err}"),
                        Err(payload) => self.mark_item_panicked(&store_w, &wid, &panic_payload_message(payload, "work item thread panicked")),
                    }
                });
                active_workers.insert(item_id, handle);
                spawned_any = true;
            }

            let latest_items = self.list_work_items_for_run(&store, &run_id);
            if active_workers.is_empty() && latest_items.iter().all(|i| i.status.is_terminal_for_run()) {
                Self::finish_run(&mut run, &latest_items, &cancel);
                let _ = persist_run(&store, &run, &[]);
                notify_scheduler();
                break;
            }
            if !spawned_any {
                wait_scheduler_wake(loop_epoch, next_retry_wait.map_or(Duration::from_millis(1000), |d| d.min(Duration::from_millis(1000))));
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
            if cancel.load(Ordering::Relaxed) { return Err("cancelled".to_owned()); }
            if item.workspace_mode == WorkspaceMode::Worktree && item.worktree_path.is_none() {
                let (branch, dir, iso_label) = provision_isolated_workspace_for_item(root, &item.run_id, &item.id, item.isolation.as_deref())?;
                item.branch = branch;
                item.worktree_path = Some(dir.display().to_string());
                item.isolation = Some(iso_label);
                item.updated_at_ms = now_ms();
                persist_work_item(store, &item)?;
            }
            let workspace_dir = item.worktree_path.as_deref().map(PathBuf::from).unwrap_or_else(|| root.to_path_buf());
            let mut captured_sid = None;
            let run_conv_id = self.get_run(store, &item.run_id).and_then(|r| r.conversation_id);
            let run_res = if item.backend == "nola" {
                run_nola_native_work_item(store, run_conv_id.as_deref(), &mut item, prompt, &workspace_dir, cancel)
            } else {
                let active_cfg = crate::config::load_active_config(store);
                let resolved_policy = crate::turn_context::resolve_turn_policy(
                    store,
                    &active_cfg,
                    run_conv_id.as_deref(),
                    None,
                    None,
                );
                crate::turn_context::ensure_external_agent_allowed(&resolved_policy)?;
                let enable_mcp_bridge = crate::execution_backends::conversation_mcp_bridge_enabled(store, run_conv_id.as_deref().unwrap_or_default());
                let db_path = store.database_path().ok().flatten();
                let plan_mode = run_conv_id
                    .as_deref()
                    .map(|cid| crate::runtime_state::load_conversation_control_state(store, cid).plan_mode)
                    .unwrap_or(false);
                let ext_policy = crate::execution_backends::ExternalTurnPolicy {
                    permission_profile: resolved_policy.effective_permission_profile,
                    plan_mode,
                };
                run_external_agent_turn(
                    &item.backend, prompt, &workspace_dir, db_path.as_deref(), run_conv_id.as_deref(), item.model.as_deref(), item.reasoning_effort.as_deref(),
                    item.external_session_id.as_deref(), enable_mcp_bridge, ext_policy, cancel,
                    |ev| if let ExternalAgentStreamEvent::SessionStarted(sid) = ev { captured_sid = Some(sid); },
                ).map(|r| r.final_text)
            };
            if let Some(sid) = captured_sid { item.external_session_id = Some(sid); }
            item.output_summary = Some(truncate_utf8(&run_res?, 4_096));
            if let Some(cmd) = &item.verify_cmd {
                if cancel.load(Ordering::Relaxed) { return Err("cancelled".to_owned()); }
                item.status = WorkItemStatus::Verifying;
                item.updated_at_ms = now_ms();
                persist_work_item(store, &item)?;
                match run_verify_command(store, &workspace_dir, cmd, cancel) {
                    Ok(output) => item.verify_output = Some(output),
                    Err(error) => { item.verify_output = Some(error.clone()); return Err(error); }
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
                Err(e) => { item.error = Some(e); item.updated_at_ms = now_ms(); persist_work_item(store, &item)?; }
            }
        }
        if matches!(item.status, WorkItemStatus::ReadyToMerge | WorkItemStatus::Failed) {
            let run_meta = self.get_run(store, &item.run_id);
            let params = BTreeMap::from([
                ("title".into(), run_meta.as_ref().map(|r| r.title.clone()).unwrap_or_else(|| item.title.clone())),
                ("detail".into(), item.title.clone()),
            ]);
            let kind = if item.status == WorkItemStatus::ReadyToMerge {
                nola_modules::NotificationKind::OrchestrationReadyToMerge
            } else {
                nola_modules::NotificationKind::OrchestrationFailed
            };
            nola_modules::dispatch_notification(store, nola_modules::NotificationCandidate {
                kind, dedupe_key: format!("orch_work:{}:{}:{:?}", item.id, item.started_at_ms.unwrap_or_default(), item.status),
                collapse_key: format!("orch:{}", item.run_id), conversation_id: run_meta.and_then(|r| r.conversation_id),
                run_id: Some(item.run_id.clone()), params, duration_secs: None, source_tag: Some("orchestrator".into()),
            }, None).map_err(|e| e.to_string())?;
        }
        Ok(item)
    }

    pub fn list_runs(&self, store: &Store) -> Vec<Value> { self.list_runs_for_conversation(store, None) }

    pub fn list_runs_for_conversation(&self, store: &Store, conversation: Option<&str>) -> Vec<Value> {
        let mut runs: Vec<OrchestrationRun> = match conversation {
            Some(id) => store.list_module_records_matching(KIND_ORCHESTRATION_RUN, "$.conversation_id", &[id]),
            None => store.list_module_records(KIND_ORCHESTRATION_RUN),
        }.unwrap_or_default();
        if runs.is_empty() { return Vec::new(); }
        runs.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        let work: Vec<WorkItem> = if conversation.is_some() {
            let ids: Vec<_> = runs.iter().map(|r| r.id.as_str()).collect();
            store.list_module_records_matching(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &ids)
        } else {
            store.list_module_records(KIND_ORCHESTRATION_WORK_ITEM)
        }.unwrap_or_default();
        let mut grouped = HashMap::<String, Vec<WorkItem>>::new();
        for item in work { grouped.entry(item.run_id.clone()).or_default().push(item); }
        runs.into_iter().map(|run| {
            let mut items = grouped.remove(&run.id).unwrap_or_default();
            items.sort_by_key(|i| i.created_at_ms);
            json!({"run": run, "work_items": items})
        }).collect()
    }

    pub fn get_run(&self, store: &Store, run_id: &str) -> Option<OrchestrationRun> {
        store.get_module_record(KIND_ORCHESTRATION_RUN, run_id).ok().flatten()
    }

    pub fn get_work_item(&self, store: &Store, work_id: &str) -> Option<WorkItem> {
        store.get_module_record(KIND_ORCHESTRATION_WORK_ITEM, work_id).ok().flatten()
    }

    pub fn list_work_items_for_run(&self, store: &Store, run_id: &str) -> Vec<WorkItem> {
        let mut items: Vec<WorkItem> = store
            .list_module_records_matching::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &[run_id])
            .unwrap_or_default().into_iter().filter(|i| i.run_id == run_id).collect();
        items.sort_by_key(|i| i.created_at_ms);
        items
    }

    pub fn get_run_detail(&self, store: &Store, run_id: &str) -> Option<Value> {
        Some(json!({"run": self.get_run(store, run_id)?, "work_items": self.list_work_items_for_run(store, run_id)}))
    }

    pub fn await_run(&self, store: &Store, run_id: &str, timeout_secs: u64, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(1, 600));
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("await_run cancelled".into()); }
            let loop_epoch = current_scheduler_epoch();
            let run = self.get_run(store, run_id).ok_or_else(|| format!("orchestration run '{run_id}' not found"))?;
            let items = self.list_work_items_for_run(store, run_id);
            let now = Instant::now();
            if run.status != OrchestrationRunStatus::Running || now >= deadline {
                return Ok(json!({"run": run, "work_items": items, "timed_out": run.status == OrchestrationRunStatus::Running}));
            }
            let max_slice = if cancel.is_some() { Duration::from_millis(200) } else { Duration::from_millis(1000) };
            wait_scheduler_wake(loop_epoch, deadline.saturating_duration_since(now).min(max_slice));
        }
    }

    pub fn cancel_run(&self, store: &Store, run_id: &str) -> Result<Value, String> {
        let run = cancel_persisted_run(store, run_id, None).map_err(|e| e.to_string())?
            .ok_or_else(|| format!("orchestration run '{run_id}' not found"))?;
        if let Ok(guard) = self.run_cancels.lock() {
            if let Some(flag) = guard.get(run_id) { flag.store(true, Ordering::Relaxed); }
        }
        notify_scheduler();
        Ok(json!({"ok": true, "run": run}))
    }

    pub fn send_followup(&'static self, store: &Store, work_id: &str, followup_prompt: &str) -> Result<WorkItem, String> {
        let mut item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if !matches!(item.status, WorkItemStatus::Failed | WorkItemStatus::Completed | WorkItemStatus::ReadyToMerge) {
            return Err("work item is not available for followup".into());
        }
        let mut run = self.get_run(store, &item.run_id).ok_or("run not found")?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut flags = self.run_cancels.lock().map_err(|e| e.to_string())?;
            if flags.contains_key(&run.id) || run.status == OrchestrationRunStatus::Running { return Err("run is still active".into()); }
            if !self.try_acquire_backend_slot(&item.backend) { return Err("backend busy".into()); }
            flags.insert(run.id.clone(), cancel.clone());
        }
        struct FollowupGuard { orch: &'static ExternalAgentOrchestrator, store: Store, run_id: String, backend: String }
        impl Drop for FollowupGuard {
            fn drop(&mut self) {
                self.orch.release_backend_slot(&self.backend);
                if let Ok(mut flags) = self.orch.run_cancels.lock() { flags.remove(&self.run_id); }
                let _ = self.store.delete_kv(&format!("{OWNER_PREFIX}{}", self.run_id));
                notify_scheduler();
            }
        }
        let _guard = FollowupGuard { orch: self, store: store.clone(), run_id: run.id.clone(), backend: item.backend.clone() };
        let work_item_id = item.id.clone();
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
            self.run_attempt(store, item, followup_prompt, Path::new(&run.workspace_root), MergePolicy::Cautious, &cancel)
        })) {
            Ok(res) => res,
            Err(payload) => {
                let msg = panic_payload_message(payload, "followup panicked");
                self.mark_item_panicked(store, &work_item_id, &msg);
                Err(format!("work item panicked: {msg}"))
            }
        };
        let items = self.list_work_items_for_run(store, &run.id);
        Self::finish_run(&mut run, &items, &cancel);
        persist_run(store, &run, &[])?;
        attempt
    }

    pub fn inspect_work_diff(&self, store: &Store, work_id: &str) -> Result<WorkDiffReport, String> {
        let item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        let Some(ref wt_str) = item.worktree_path else {
            return Ok(WorkDiffReport {
                work_id: item.id, branch: item.branch, worktree_path: None, status: item.status,
                git_status: String::new(), diff_stat: String::new(), diff_patch: String::new(), verify_output: item.verify_output,
            });
        };
        let wt_path = Path::new(wt_str);
        if item.branch.is_none() {
            let repo_root = self.get_run(store, &item.run_id).map(|r| PathBuf::from(r.workspace_root)).unwrap_or_else(|| wt_path.to_path_buf());
            let iso = non_git_sandbox(&item, repo_root, wt_path.to_path_buf());
            let modified = iso.collect_modified_files().unwrap_or_default();
            return Ok(WorkDiffReport {
                work_id: item.id, branch: None, worktree_path: item.worktree_path, status: item.status,
                git_status: modified.iter().map(|p| format!("M {}", p.display())).collect::<Vec<_>>().join("\n"),
                diff_stat: format!("{} file(s) modified in {:?} sandbox", modified.len(), iso.backend),
                diff_patch: String::new(), verify_output: item.verify_output,
            });
        }
        let base_ref = self.get_run(store, &item.run_id)
            .map(|r| git_stdout(Path::new(&r.workspace_root), &["rev-parse", "HEAD"]))
            .filter(|s| !s.is_empty()).unwrap_or_else(|| "HEAD".into());
        let git_status = git_stdout(wt_path, &["status", "--short"]);
        let diff_stat = git_stdout(wt_path, &["diff", "--stat", &base_ref]);
        let patch_out = git_command().current_dir(wt_path).args(["diff", &base_ref]).output()
            .map(|o| truncate_utf8(&String::from_utf8_lossy(&o.stdout), MAX_DIFF_BYTES)).unwrap_or_default();
        Ok(WorkDiffReport {
            work_id: item.id, branch: item.branch, worktree_path: item.worktree_path, status: item.status,
            git_status, diff_stat, diff_patch: patch_out, verify_output: item.verify_output,
        })
    }

    pub fn merge_work_branch(&self, store: &Store, work_id: &str) -> Result<WorkItem, String> {
        static MERGE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _merge_guard = MERGE_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
        let mut item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if !matches!(item.status, WorkItemStatus::ReadyToMerge | WorkItemStatus::Completed) {
            return Err(format!("work item '{work_id}' is not ready to merge (status: {:?})", item.status));
        }
        let run = self.get_run(store, &item.run_id).ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        let wt_str = item.worktree_path.clone().ok_or("work item has no worktree path")?;
        let (wt_path, repo_root) = (Path::new(&wt_str), Path::new(&run.workspace_root));

        let Some(branch) = item.branch.clone() else {
            let iso = non_git_sandbox(&item, repo_root.to_path_buf(), wt_path.to_path_buf());
            iso.apply_back_to_base()?;
            let _ = release_isolated_workspace(&iso);
            item.status = WorkItemStatus::Merged;
            item.updated_at_ms = now_ms();
            persist_work_item(store, &item)?;
            return Ok(item);
        };

        let status_out = git_command().current_dir(wt_path).args(["status", "--porcelain"]).output()
            .map_err(|e| format!("git status failed in worktree: {e}"))?;
        if !String::from_utf8_lossy(&status_out.stdout).trim().is_empty() {
            let add_out = git_command().current_dir(wt_path).args(["add", "-A"]).output()
                .map_err(|e| format!("git add failed in worktree: {e}"))?;
            if !add_out.status.success() {
                return Err(format!("git add failed: {}", String::from_utf8_lossy(&add_out.stderr).trim()));
            }
            let commit_msg = format!("chore(agent): {} ({})", item.title, item.backend);
            let commit_out = git_command().current_dir(wt_path)
                .args(["-c", "user.name=Nola Agent", "-c", "user.email=agent@nola.local", "commit", "-m", &commit_msg])
                .output().map_err(|e| format!("git commit failed in worktree: {e}"))?;
            if !commit_out.status.success() {
                return Err(format!("git commit failed: {}", String::from_utf8_lossy(&commit_out.stderr).trim()));
            }
        }

        let merge_msg = format!("merge(agent): {} via {}", item.title, item.backend);
        {
            let repo_lock = repo_git_lock(repo_root);
            let _repo_guard = repo_lock.lock().unwrap_or_else(|e| e.into_inner());
            let merge_out = git_command().current_dir(repo_root)
                .args(["-c", "user.name=Nola Agent", "-c", "user.email=agent@nola.local", "merge", "--no-ff", "-m", &merge_msg, &branch])
                .output().map_err(|e| format!("git merge failed: {e}"))?;
            if !merge_out.status.success() {
                let _ = git_command().current_dir(repo_root).args(["merge", "--abort"]).output();
                return Err(format!(
                    "merge conflict merging branch '{branch}' (merge aborted, worktree preserved): {}",
                    String::from_utf8_lossy(&merge_out.stderr).trim()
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
        let mut item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if matches!(item.status, WorkItemStatus::Running | WorkItemStatus::Verifying) {
            return Err(format!("cannot discard active work item '{work_id}' while {:?}; cancel the run first", item.status));
        }
        let run = self.get_run(store, &item.run_id).ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        if item.branch.is_none() {
            if let Some(ref wt_str) = item.worktree_path {
                let _ = release_isolated_workspace(&non_git_sandbox(&item, PathBuf::from(&run.workspace_root), PathBuf::from(wt_str)));
            }
        } else {
            cleanup_worktree_and_branch(Path::new(&run.workspace_root), item.worktree_path.as_deref(), item.branch.as_deref());
        }
        item.status = WorkItemStatus::Discarded;
        item.updated_at_ms = now_ms();
        persist_work_item(store, &item)?;
        Ok(item)
    }
}

fn run_nola_native_work_item(
    store: &Store, conversation_id: Option<&str>, item: &mut WorkItem,
    prompt: &str, workspace_dir: &Path, cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    crate::execution_backends::ensure_external_expert_runner_registered();
    if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    let mut cfg = load_active_config(store);
    let parent_control = conversation_id.map(str::trim).filter(|s| !s.is_empty())
        .map(|cid| crate::runtime_state::load_conversation_control_state(store, cid));
    let mut local_parent_route = None;
    if let Some(parent_model) = parent_control.as_ref().and_then(|c| c.model_override.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((conn_id, model_name)) = resolve_requested_model_selection(store, &cfg, parent_model) {
            if let Some(local) = conn_id.strip_prefix("local:") {
                if let Ok(conn) = crate::model_control::routing::local_connection(store, &cfg, Some(local)) {
                    if let Some(first) = conn.models.first() { local_parent_route = Some(cfg.configured_route(&conn, &first.id)); }
                }
            } else {
                cfg.llm.default_model = Some(crate::config::DefaultModelSelection { connection: conn_id, model: model_name });
            }
        }
    }
    let mut route = match local_parent_route { Some(r) => r, None => resolve_model_route(&cfg)? };
    crate::config::ensure_fresh_route_credentials(store, &mut route);
    if let Some(effort) = parent_control.as_ref().and_then(|c| c.reasoning_effort.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
        route.reasoning_effort = Some(effort.to_string());
        if !effort.eq_ignore_ascii_case("none") { route.capabilities.reasoning = true; }
    }

    let turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, conversation_id, None, None);
    let profile = turn_policy.effective_permission_profile;
    let workspace_trusted = profile == nola_types::PermissionProfile::AllowAll;
    let network_allowed = turn_policy.network_allowed;

    let base_caller: Arc<dyn nola_engine::ModelCaller> = Arc::new(
        crate::config::http_model_caller(300).map_err(|e| e.to_string())?
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
            .with_fallbacks(crate::config::fallback_resolver(&cfg)),
    );
    let parsed_tier = item.model_tier.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ModelTier::parse_strict).transpose()?;
    let expert_raw: Option<Value> = item.expert_id.as_deref()
        .and_then(|eid| store.get_module_record::<Value>("expert_peer", eid).ok().flatten());
    let expert_model_override = expert_raw.as_ref().and_then(|raw| {
        nola_engine::subagents::expert_model_override(raw)
            .or_else(|| raw.get("modelOverride").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
    });
    let call_spec = ExecutionTargetSpec {
        execution_backend: Some("nola".into()), model_tier: parsed_tier,
        model: item.model.clone(), reasoning_effort: item.reasoning_effort.clone(),
    };
    let resolved_target = nola_engine::expert_executor::resolve_execution_target_for_owner(
        conversation_id, &base_caller, store, &mut route, Some(&call_spec), expert_raw.as_ref(),
        expert_model_override, expert_raw.as_ref().and_then(nola_engine::subagents::expert_reasoning_effort),
        workspace_dir, network_allowed, item.expert_id.is_none(),
    )?;
    let resolved_model = resolved_target.resolved_model.trim();
    let mut changed = false;
    if !resolved_model.is_empty() && item.model.as_deref() != Some(resolved_model) {
        item.model = Some(resolved_model.to_string());
        changed = true;
    }
    if item.reasoning_effort != resolved_target.reasoning_effort {
        item.reasoning_effort = resolved_target.reasoning_effort.clone();
        changed = true;
    }
    if changed { item.updated_at_ms = now_ms(); let _ = persist_work_item(store, item); }

    let mut reg = nola_tools::ToolRegistry::with_builtin_tools();
    reg.unregister("request_user_input");
    let home = Some(crate::config::default_home_dir());
    let mut policy = nola_engine::EffectivePolicy::load(workspace_dir, home.as_deref(), workspace_trusted, Some(profile), network_allowed);
    crate::web_api::apply_store_user_permission_rules(store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(&mut policy, turn_policy.enable_local_dev_tools);
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        policy.apply_durable_grants(store, cid, workspace_dir);
    }
    let hooks = crate::web_api::load_configured_hooks(store, workspace_dir, home.as_deref(), workspace_trusted);

    let session_id = format!("orch_work_{}", item.id);
    let resume = store.get_session(&session_id).ok().flatten().is_some();
    let mut ctx = nola_tools::ToolContext::new(workspace_dir).with_session_id(session_id.clone()).with_cancel(Arc::clone(cancel));
    ctx.interactive_user_input = false;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = policy.profile;
    ctx.sandbox_mode = nola_tools::SandboxMode::Auto;

    let engine = nola_engine::AgentEngine::new(store.clone(), Arc::new(reg), resolved_target.caller)
        .with_source_delivery_check(crate::check_source_delivery);
    let run_cfg = nola_engine::AgentRunConfig {
        session_id: Some(session_id), resume, route,
        frozen_system_blocks: vec![nola_types::FrozenSystemBlock {
            id: "nola_orchestrator_worker".into(),
            text: format!(
                "You are a focused Nola DAG worker operating in workspace '{}'. \
                 Use your workspace tools (files, search, shell, git) to complete and verify the assigned task concisely and accurately.",
                workspace_dir.display()
            ),
        }],
        host_capabilities: nola_types::HostCapabilities { interactive_user_input: false, network_allowed },
        policy, hooks, approval: None, max_steps: 24, force_tool_set: nola_engine::ForceToolSet::Auto,
        stream: false, json_schema: None, cancel: Arc::clone(cancel), auto_recall_memory: false, inbox: None,
    };
    let res = engine.run(&ctx, prompt, run_cfg, |_| {}).map_err(|e| e.to_string())?;
    if res.cancelled || cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    if let Some(reason) = res.stop_reason { return Err(reason); }
    Ok(res.final_text)
}

pub fn list_background_task_summaries(store: &Store, conversation_id: &str) -> Vec<BackgroundTaskSummary> {
    store.with_read_snapshot(|view| background_task_summaries(view, conversation_id)).unwrap_or_default()
}

pub(crate) fn background_task_summaries(
    view: &nola_store::db::StoreSnapshot<'_>, conversation_id: &str,
) -> Result<Vec<BackgroundTaskSummary>, nola_store::StoreError> {
    let matching_run_ids: HashSet<String> = view
        .conversation_records::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &[conversation_id])?.into_iter()
        .filter(|r| r.conversation_id.as_deref().is_some_and(|owner| nola_types::same_session_id(owner, conversation_id)))
        .map(|r| r.id).collect();
    if matching_run_ids.is_empty() { return Ok(Vec::new()); }
    let owners: Vec<_> = matching_run_ids.iter().map(String::as_str).collect();
    Ok(view.list_module_records_matching::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &owners)?.into_iter()
        .filter(|item| matching_run_ids.contains(&item.run_id))
        .map(|item| {
            let kind = match (item.role_kind, item.backend.as_str()) {
                (WorkRoleKind::Expert, _) => "expert",
                (WorkRoleKind::Subagent, "nola") => "subagent",
                (WorkRoleKind::Subagent, _) => "external_agent",
            }.to_string();
            let status = match item.status {
                WorkItemStatus::Queued | WorkItemStatus::WaitingQuota => "queued",
                WorkItemStatus::Running | WorkItemStatus::Verifying => "running",
                WorkItemStatus::ReadyToMerge | WorkItemStatus::Completed | WorkItemStatus::Merged => "completed",
                WorkItemStatus::Discarded | WorkItemStatus::Cancelled => "cancelled",
                WorkItemStatus::Failed => "failed",
            }.to_string();
            BackgroundTaskSummary {
                verify_check_number: None,
                assignment: None, claimed_by_node_id: None, model_source: None,
                waiting_for_coordinator: false,
                id: item.id, title: item.title,
                role: item.expert_name.clone().unwrap_or_else(|| item.backend.clone()),
                status, kind,
                summary: item.error.or(item.output_summary).map(|s| s.chars().take(240).collect()),
                active_tool: Some(item.backend.clone()), steps: 1,
                parent_task_id: Some(item.run_id), child_session_id: item.external_session_id,
                worktree_path: item.worktree_path, branch: item.branch,
                execution_backend: Some(item.backend), resolved_model: item.model,
                reasoning_effort: item.reasoning_effort, updated_at_ms: item.updated_at_ms,
            }
        }).collect())
}

pub fn summarize_work_items_by_backend(items: &[WorkItem]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in items { *counts.entry(item.backend.clone()).or_insert(0) += 1; }
    counts
}
