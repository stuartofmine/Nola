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
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_engine::BackgroundTaskSummary;
use nola_store::Store;
use nola_types::{new_id, now_ms, ExpertPeer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{load_active_config, resolve_model_route, resolve_requested_model_selection};
use crate::execution_backends::{
    is_external_backend, query_usage, run_external_agent_turn, ExternalAgentStreamEvent,
};

const KIND_ORCHESTRATION_RUN: &str = "orchestration_run";
const KIND_ORCHESTRATION_WORK_ITEM: &str = "orchestration_work_item";
const DEFAULT_MAX_CONCURRENT_PER_BACKEND: usize = 2;
const MAX_DIFF_BYTES: usize = 64 * 1024;
const MAX_VERIFY_OUTPUT_BYTES: usize = 32 * 1024;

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
                | Self::WaitingQuota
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
    #[serde(default)]
    pub workspace_mode: Option<WorkspaceMode>,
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
    pub workspace_mode: WorkspaceMode,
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

pub fn provision_worktree(
    repo_root: &Path,
    run_id: &str,
    work_id: &str,
) -> Result<(String, PathBuf), String> {
    let run_short: String = run_id.chars().take(12).collect();
    let work_short: String = work_id.chars().take(12).collect();
    let branch = format!("nola-agent/{run_short}/{work_short}");
    let worktrees_parent = repo_root.join(".nola-worktrees");
    fs::create_dir_all(&worktrees_parent)
        .map_err(|e| format!("failed to create .nola-worktrees dir: {e}"))?;
    let worktree_dir = worktrees_parent.join(work_id);

    let out = Command::new("git")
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

fn cleanup_worktree_and_branch(repo_root: &Path, worktree_path: Option<&str>, branch: Option<&str>) {
    if let Some(wt) = worktree_path {
        let _ = Command::new("git")
            .current_dir(repo_root)
            .args(["worktree", "remove", "--force", wt])
            .output();
    }
    if let Some(br) = branch {
        let _ = Command::new("git")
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

fn backend_quota_limited(backend: &str) -> Option<String> {
    let usages = query_usage(Some(backend), false);
    for u in usages {
        if u["limit_reached"].as_bool() == Some(true) || u["allowed"].as_bool() == Some(false) {
            let summary = u["summary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("quota limit reached");
            return Some(format!("{backend}: {summary}"));
        }
    }
    None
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
        let count = guard.entry(backend.to_string()).or_insert(0);
        if *count < DEFAULT_MAX_CONCURRENT_PER_BACKEND {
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
            let model = spec
                .model
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    expert_peer
                        .as_ref()
                        .and_then(|p| p.model_override.clone())
                        .filter(|s| !s.trim().is_empty())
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
                workspace_mode,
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
        let mut active_workers: HashMap<String, std::thread::JoinHandle<()>> = HashMap::new();

        loop {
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
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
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
            for mut item in items.iter().cloned() {
                if item.status != WorkItemStatus::Queued {
                    continue;
                }
                // Check if any upstream dependency failed, was cancelled, or hit quota -> fail downstream cleanly.
                let dep_failed = item.depends_on.iter().any(|d| {
                    matches!(
                        status_by_id.get(d),
                        Some(
                            WorkItemStatus::Failed
                                | WorkItemStatus::Cancelled
                                | WorkItemStatus::Discarded
                                | WorkItemStatus::WaitingQuota
                        )
                    )
                });
                if dep_failed {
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
                if item.backend != "nola" {
                    if let Some(quota_reason) = backend_quota_limited(&item.backend) {
                        item.status = WorkItemStatus::WaitingQuota;
                        item.error = Some(quota_reason);
                        item.updated_at_ms = now_ms();
                        let _ = persist_work_item(&store, &item);
                        continue;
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
                item.started_at_ms = Some(now_ms());
                item.updated_at_ms = now_ms();
                let _ = persist_work_item(&store, &item);

                let store_w = store.clone();
                let cancel_w = Arc::clone(&cancel);
                let repo_root = PathBuf::from(&run.workspace_root);
                let merge_policy = run.merge_policy;
                let item_id = item.id.clone();
                let handle = std::thread::spawn(move || {
                    let backend = item.backend.clone();
                    let result = self.run_attempt(&store_w, item, &effective_prompt, &repo_root, merge_policy, &cancel_w);
                    self.release_backend_slot(&backend);
                    if let Err(err) = result {
                        eprintln!("nola: orchestration persistence failed: {err}");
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
                break;
            }

            if !spawned_any {
                std::thread::sleep(Duration::from_millis(120));
            }
        }

        if let Ok(mut guard) = self.run_cancels.lock() {
            guard.remove(&run_id);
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
                let (branch, dir) = provision_worktree(root, &item.run_id, &item.id)?;
                item.branch = Some(branch);
                item.worktree_path = Some(dir.display().to_string());
                item.updated_at_ms = now_ms();
                persist_work_item(store, &item)?;
            }
            let workspace_dir = item.worktree_path.as_deref().map(Path::new).unwrap_or(root);
            let mut captured_sid: Option<String> = None;
            let run_res: Result<String, String> = if item.backend == "nola" {
                run_nola_native_work_item(
                    store,
                    prompt,
                    workspace_dir,
                    item.model.as_deref(),
                    cancel,
                )
            } else {
                run_external_agent_turn(
                    &item.backend,
                    prompt,
                    workspace_dir,
                    item.model.as_deref(),
                    None,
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
                match run_verify_command(workspace_dir, cmd, cancel) {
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
            if let Ok(merged) = self.merge_work_branch(store, &item.id) {
                return Ok(merged);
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

    pub fn await_run(&self, store: &Store, run_id: &str, timeout_secs: u64) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(1, 600));
        loop {
            let Some(run) = self.get_run(store, run_id) else {
                return Err(format!("orchestration run '{run_id}' not found"));
            };
            let items = self.list_work_items_for_run(store, run_id);
            if run.status != OrchestrationRunStatus::Running || Instant::now() >= deadline {
                return Ok(json!({
                    "run": run,
                    "work_items": items,
                    "timed_out": run.status == OrchestrationRunStatus::Running
                }));
            }
            std::thread::sleep(Duration::from_millis(150));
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
        let backend = item.backend.clone();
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
            let attempt = self.run_attempt(store, item, followup_prompt, Path::new(&run.workspace_root), MergePolicy::Cautious, &cancel);
            let items = self.list_work_items_for_run(store, &run.id);
            Self::finish_run(&mut run, &items, &cancel);
            persist_run(store, &run, &[])?;
            attempt
        })();
        self.release_backend_slot(&backend);
        self.run_cancels.lock().map_err(|e| e.to_string())?.remove(&run.id);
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
        // Diff against the main repo's HEAD (merge-base) so commits created by external
        // CLI agents on their isolated branch are included in review diffs.
        let base_ref = self
            .get_run(store, &item.run_id)
            .and_then(|run| {
                let out = Command::new("git")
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
        let status_out = Command::new("git")
            .current_dir(wt_path)
            .args(["status", "--short"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let stat_out = Command::new("git")
            .current_dir(wt_path)
            .args(["diff", "--stat", &base_ref])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let patch_out = Command::new("git")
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
        let branch = item
            .branch
            .clone()
            .ok_or_else(|| "work item has no isolated branch to merge".to_string())?;
        let wt_str = item
            .worktree_path
            .clone()
            .ok_or_else(|| "work item has no worktree path".to_string())?;
        let wt_path = Path::new(&wt_str);
        let repo_root = Path::new(&run.workspace_root);

        // Commit any uncommitted edits in the isolated worktree onto its agent branch.
        let status_out = Command::new("git")
            .current_dir(wt_path)
            .args(["status", "--porcelain"])
            .output()
            .map_err(|e| format!("git status failed in worktree: {e}"))?;
        if !String::from_utf8_lossy(&status_out.stdout).trim().is_empty() {
            let add_out = Command::new("git")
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
            let commit_out = Command::new("git")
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

        // Merge agent branch cleanly into main workspace.
        let merge_msg = format!("merge(agent): {} via {}", item.title, item.backend);
        let merge_out = Command::new("git")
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
            let _ = Command::new("git")
                .current_dir(repo_root)
                .args(["merge", "--abort"])
                .output();
            let err = String::from_utf8_lossy(&merge_out.stderr).trim().to_string();
            return Err(format!(
                "merge conflict merging branch '{branch}' (merge aborted, worktree preserved): {err}"
            ));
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
        cleanup_worktree_and_branch(
            Path::new(&run.workspace_root),
            item.worktree_path.as_deref(),
            item.branch.as_deref(),
        );
        item.status = WorkItemStatus::Discarded;
        item.updated_at_ms = now_ms();
        persist_work_item(store, &item)?;
        Ok(item)
    }
}

/// Execute a `"nola"` built-in engine work item as a leaf worker inside `workspace_dir`
/// (with no recursive orchestration or interactive UI tools).
fn run_nola_native_work_item(
    store: &Store,
    prompt: &str,
    workspace_dir: &Path,
    model_override: Option<&str>,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let mut cfg = load_active_config(store);
    if let Some(mid) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((conn_id, model_name)) = resolve_requested_model_selection(store, &cfg, mid) {
            cfg.llm.default_model = Some(crate::config::DefaultModelSelection {
                connection: conn_id,
                model: model_name,
            });
        }
    }
    let route = resolve_model_route(&cfg)?;
    let client = crate::config::shared_llm_client(180).map_err(|e| e.to_string())?;
    let llm_req = nola_types::StructuredModelRequest {
        frozen_system_prefix: vec![nola_types::FrozenSystemBlock {
            id: "nola_orchestrator_worker".to_string(),
            text: format!(
                "You are a focused Nola leaf worker operating in workspace '{}'. Complete the assigned task concisely and accurately.",
                workspace_dir.display()
            ),
        }],
        prefix_stable_tools: Vec::new(),
        history: vec![nola_types::HistoryMessage::User {
            content: prompt.to_string(),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: 4096,
        json_schema: None,
    };
    let mut final_text = String::new();
    let resp = client
        .complete_cancellable(
            &route,
            &llm_req,
            &nola_types::GenerationParams::default(),
            Some(Arc::clone(cancel)),
            true,
            &mut |delta| {
                if let nola_types::ModelStreamDelta::Text(t) = delta {
                    final_text.push_str(&t);
                }
            },
        )
        .map_err(|e| e.to_string())?;
    if final_text.trim().is_empty() && !resp.content.trim().is_empty() {
        final_text = resp.content;
    }
    Ok(final_text)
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
                active_tool: Some(item.backend),
                steps: 1,
                parent_task_id: Some(item.run_id),
                child_session_id: item.external_session_id,
                worktree_path: item.worktree_path,
                branch: item.branch,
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
