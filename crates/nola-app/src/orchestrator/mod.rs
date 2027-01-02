// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Rust Core Multi-External-Agent Orchestrator.

pub(crate) mod keeper;
mod scheduler;
pub mod tools;
pub(crate) mod view;
mod worker;
mod workspace;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_engine::BackgroundTaskSummary;
use nola_store::db::{StoreSnapshot, StoreTx};
use nola_store::{Store, StoreError};
use nola_types::{new_id, now_ms, ExpertPeer, ModelTier};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::execution_backends::is_external_backend;
use crate::tui::i18n::TuiLocale;
pub use scheduler::check_usage_entry_quota_limited;
use scheduler::{current_epoch, notify_scheduler, settle_notifications, wait_for_change};

const KIND_ORCHESTRATION_RUN: &str = "orchestration_run";
const KIND_ORCHESTRATION_WORK_ITEM: &str = "orchestration_work_item";
/// Names the process that schedules a run. Present exactly while its scheduler is alive.
const OWNER_PREFIX: &str = "orchestration_owner:";
/// Why an item was skipped. A follow-up on the failed task runs the skipped ones as well.
pub(crate) const UPSTREAM_STOPPED: &str = "skipped: a task it depends on did not finish";
pub(crate) const COPY_IS_GONE: &str = "the folder with this result was deleted. Continue the task to do it again, or discard it";
/// How long an action waits for a run that is just stopping.
const STOPPING_GRACE: Duration = Duration::from_secs(5);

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
    #[serde(flatten)]
    pub state: WorkItemState,
}

/// What the scheduler and the clients know about the current attempt and its result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkItemState {
    /// Tool the agent is using right now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_tool: Option<String>,
    /// The agent lost its model and tries again: which try, and how many it makes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retrying: Option<(u32, u32)>,
    /// Tools the agent has used so far.
    pub steps: u32,
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    /// Failed attempts since the last instruction, and when the next one starts.
    #[serde(skip_serializing_if = "is_zero")]
    pub attempts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at_ms: Option<i64>,
    /// Instruction for the next attempt, in place of the original prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followup: Option<String>,
    /// Commit the work started from, and the commit that holds its result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<String>,
    /// Folder the agent runs in when the workspace is a subfolder of its repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<String>,
}

fn is_zero(n: &u32) -> bool { *n == 0 }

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

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes { return s.to_string(); }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    format!("{}...\n[truncated]", &s[..end])
}

fn plain(error: StoreError) -> String {
    match error { StoreError::Other(message) => message, other => other.to_string() }
}

fn refuse<T>(message: impl Into<String>) -> Result<T, StoreError> { Err(StoreError::Other(message.into())) }

fn owner_key(run_id: &str) -> String { format!("{OWNER_PREFIX}{run_id}") }

/// The store returns records by their last change. Rows in a list must not trade places with every update.
fn in_dispatch_order(run: &OrchestrationRun, items: &mut [WorkItem]) {
    items.sort_by_key(|item| run.work_item_ids.iter().position(|id| *id == item.id).unwrap_or(usize::MAX));
}

/// Mark this process as the scheduler of a run. The token tells two schedulers of one process apart.
fn claim_run(tx: &StoreTx<'_>, run_id: &str) -> Result<Value, StoreError> {
    let pid = std::process::id();
    let owner = json!({"host_worker_pid": pid, "host_worker_birth": crate::daemon::host_worker_birth(pid), "token": new_id()});
    tx.set_kv(&owner_key(run_id), &owner)?;
    Ok(owner)
}

/// Records read the same way inside a write and from a snapshot.
trait Records {
    fn record<T: serde::de::DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError>;
}
impl Records for StoreTx<'_> {
    fn record<T: serde::de::DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> { self.get_module_record(kind, id) }
}
impl Records for StoreSnapshot<'_> {
    fn record<T: serde::de::DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> { self.get_module_record(kind, id) }
}

fn load_run(records: &impl Records, run_id: &str) -> Result<OrchestrationRun, StoreError> {
    records.record(KIND_ORCHESTRATION_RUN, run_id)?
        .ok_or_else(|| StoreError::Other(format!("orchestration run '{run_id}' not found")))
}

fn load_run_items(records: &impl Records, run: &OrchestrationRun) -> Result<Vec<WorkItem>, StoreError> {
    let mut items = Vec::with_capacity(run.work_item_ids.len());
    for id in &run.work_item_ids {
        items.extend(records.record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, id)?.filter(|item| item.run_id == run.id));
    }
    Ok(items)
}

fn put_item(tx: &StoreTx<'_>, item: &mut WorkItem) -> Result<(), StoreError> {
    item.updated_at_ms = now_ms();
    tx.put_module_record(KIND_ORCHESTRATION_WORK_ITEM, &item.id, item)
}

/// Change the stored item. The change sees what is stored now, not an older copy.
fn update_item(store: &Store, id: &str, change: impl FnOnce(&mut WorkItem) -> Result<(), String>) -> Result<WorkItem, String> {
    store.with_write_tx(|tx| {
        let Some(mut item) = tx.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, id)? else { return refuse(format!("work item '{id}' not found")) };
        change(&mut item).map_err(StoreError::Other)?;
        put_item(tx, &mut item)?;
        Ok(item)
    }).map_err(plain)
}

/// What a program says that ends while the work of its conversation goes on.
pub(crate) fn still_working(store: &Store, conversation: &str, locale: TuiLocale) -> Option<String> {
    let scope = RunScope { conversation: Some(conversation), workspace: None };
    let open: usize = ExternalAgentOrchestrator::global().list_runs(store, scope, locale).iter()
        .filter(|entry| entry["run"]["status"] == "running")
        .map(|entry| entry["work_items"].as_array().map_or(0, |items| items.iter().filter(|item| {
            matches!(item["status"].as_str(), Some("queued" | "waiting_quota" | "running" | "verifying"))
        }).count())).sum();
    (open > 0).then(|| locale.pick([
        "Tasks that go on in the background: {}. See them with: nola orch", "{} 个任务在后台继续运行，用 nola orch 查看。", "{} 個任務在背景繼續執行，用 nola orch 檢視。",
        "{} 件のタスクがバックグラウンドで続いています。確認: nola orch", "작업 {}개가 백그라운드에서 계속됩니다. 확인: nola orch",
        "Aufgaben, die im Hintergrund weiterlaufen: {}. Anzeigen mit: nola orch", "Tareas que siguen en segundo plano: {}. Consúltalas con: nola orch",
        "Tâches qui continuent en arrière-plan : {}. Pour les voir : nola orch", "Задач продолжает работу в фоне: {}. Посмотреть: nola orch", "Tarefas que continuam em segundo plano: {}. Veja com: nola orch", "المهام التي تستمر في الخلفية: {}. اعرضها عبر: nola orch", "Attività che proseguono in background: {}. Visualizzale con: nola orch", "बैकग्राउंड में चलने वाले कार्य: {}। इन्हें देखें: nola orch", "Tugas yang berjalan di latar belakang: {}. Lihat dengan: nola orch",
    ]).replace("{}", &open.to_string()))
}

/// Finished and all items of the runs that a living process looks after, by conversation.
pub(crate) fn work_in_progress(store: &Store) -> HashMap<String, (usize, usize)> {
    let mut work = HashMap::<String, (usize, usize)>::new();
    let runs = store.list_kv_prefix(OWNER_PREFIX).unwrap_or_default().into_iter().filter_map(|(key, owner)| {
        if crate::daemon::host_worker_alive(&owner) == Some(false) { return None; }
        let run = store.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &key[OWNER_PREFIX.len()..]).ok()??;
        let items = store.with_read_snapshot(|view| load_run_items(view, &run)).ok()?;
        let done = items.iter().filter(|item| item.status.is_terminal_for_run()).count();
        Some((run.conversation_id.filter(|_| run.status == OrchestrationRunStatus::Running)?, done, items.len()))
    });
    for (conversation, done, total) in runs {
        let counts = work.entry(conversation).or_default();
        *counts = (counts.0 + done, counts.1 + total);
    }
    work
}

/// The process that looks after this run was killed. It must not look like it is still working.
fn is_abandoned(store: &Store, run: &OrchestrationRun) -> bool {
    run.status == OrchestrationRunStatus::Running
        && store.get_kv(&owner_key(&run.id)).ok().flatten().is_some_and(|owner| crate::daemon::host_worker_alive(&owner) == Some(false))
}

pub(crate) fn recover_interrupted_runs(store: &Store) {
    crate::execution_backends::stop_orphaned_agents(store.database_path().ok().flatten().as_deref());
    let res = store.list_kv_prefix(OWNER_PREFIX).and_then(|owners| {
        for (key, owner) in owners {
            if crate::daemon::host_worker_alive(&owner) != Some(false) { continue; }
            let Some(run) = stop_persisted_run(store, &key[OWNER_PREFIX.len()..], Some(&owner))? else { continue };
            let items = store.with_read_snapshot(|view| load_run_items(view, &run))?;
            give_back_copies(store, &run, items);
        }
        Ok(())
    });
    if let Err(e) = res { eprintln!("nola: orchestration recovery deferred: {e}"); }
    scheduler::settle_old_notifications(store);
}

/// Remove the copies of stopped items, except those with changes worth continuing. Of these, record how much there is.
fn give_back_copies(store: &Store, run: &OrchestrationRun, items: Vec<WorkItem>) {
    let _guard = workspace::merge_guard(store);
    for item in items {
        // Read again: until the guard was ours, a follow-up could take the item up.
        let stored = store.with_read_snapshot(|view| view.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, &item.id)).ok().flatten();
        let Some(mut item) = stored.filter(|item| item.status == WorkItemStatus::Cancelled && item.workspace_mode == WorkspaceMode::Worktree) else { continue };
        let had_copy = item.worktree_path.is_some();
        workspace::release_if_untouched(Path::new(&run.workspace_root), &mut item);
        if !had_copy { continue; }
        let _ = update_item(store, &item.id, |stored| {
            if stored.status != WorkItemStatus::Cancelled { return Err("changed".into()); }
            stored.worktree_path = item.worktree_path.clone();
            stored.branch = item.branch.clone();
            stored.state.files_changed = item.state.files_changed;
            stored.state.insertions = item.state.insertions;
            stored.state.deletions = item.state.deletions;
            stored.state.work_dir = item.state.work_dir.clone();
            Ok(())
        });
    }
}

/// Stop a run in the store. `gone` names a scheduler whose process no longer exists.
fn stop_persisted_run(store: &Store, id: &str, gone: Option<&Value>) -> Result<Option<OrchestrationRun>, StoreError> {
    stop_persisted_run_impl(store, id, gone, true).map(|opt| opt.map(|(run, _)| run))
}

fn stop_persisted_run_with_owner(store: &Store, id: &str) -> Result<Option<(OrchestrationRun, Option<Value>)>, StoreError> {
    stop_persisted_run_impl(store, id, None, true)
}

fn stop_persisted_run_preserving_owner(store: &Store, id: &str, owner: &Value) -> Result<Option<OrchestrationRun>, StoreError> {
    stop_persisted_run_impl(store, id, Some(owner), false).map(|opt| opt.map(|(run, _)| run))
}

fn stop_persisted_run_impl(store: &Store, id: &str, gone: Option<&Value>, delete_owner: bool) -> Result<Option<(OrchestrationRun, Option<Value>)>, StoreError> {
    store.with_write_tx(|tx| {
        let key = owner_key(id);
        let existing_owner = tx.get_kv(&key)?;
        if gone.is_some() && existing_owner.as_ref() != gone { return Ok(None); }
        if gone.is_some() && delete_owner { tx.delete_kv(&key)?; }
        let Some(mut run) = tx.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, id)? else { return Ok(None) };
        if run.status == OrchestrationRunStatus::Running {
            run.status = OrchestrationRunStatus::Cancelled;
            run.updated_at_ms = now_ms();
            for mut item in load_run_items(tx, &run)? {
                if item.status.is_terminal_for_run() { continue; }
                if gone.is_some() {
                    item.error = Some(if matches!(item.status, WorkItemStatus::Running | WorkItemStatus::Verifying) {
                        "Nola was closed while this task was running. Send a follow-up to continue it."
                    } else { "Nola was closed before this task started. Send a follow-up to start it." }.into());
                }
                item.status = WorkItemStatus::Cancelled;
                item.finished_at_ms = Some(run.updated_at_ms);
                (item.state.active_tool, item.state.retrying) = (None, None);
                item.state.retry_at_ms = None;
                put_item(tx, &mut item)?;
            }
            tx.put_module_record(KIND_ORCHESTRATION_RUN, id, &run)?;
        }
        Ok(Some((run, existing_owner)))
    })
}

/// Which runs to list. Everything when empty.
#[derive(Clone, Copy, Default)]
pub(crate) struct RunScope<'a> { pub conversation: Option<&'a str>, pub workspace: Option<&'a Path> }

/// What a follow-up needs before it can start.
enum Followup { Queued(WorkItem, Option<Value>), RunIsStopping }

/// Only the lifetime of a live run can carry a device reader. A keeper or
/// resumed worker reconstructs durable access from the owning conversation.
#[derive(Clone, Default)]
struct WorkerSources {
    tools: Option<Arc<nola_tools::ToolDelegation>>,
    parent_disclosure: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

pub struct ExternalAgentOrchestrator {
    run_cancels: Mutex<HashMap<String, (Value, Arc<AtomicBool>)>>,
    backend_in_flight: Mutex<HashMap<String, usize>>,
}

impl Default for ExternalAgentOrchestrator {
    fn default() -> Self { Self::new() }
}

impl ExternalAgentOrchestrator {
    pub fn new() -> Self {
        Self { run_cancels: Mutex::new(HashMap::new()), backend_in_flight: Mutex::new(HashMap::new()) }
    }

    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ExternalAgentOrchestrator> = OnceLock::new();
        GLOBAL.get_or_init(ExternalAgentOrchestrator::new)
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
        self.dispatch(store, title, conversation_id, workspace_root, merge_policy, specs, max_concurrency, WorkerSources::default())
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &'static self, store: &Store, title: String, conversation_id: Option<String>,
        workspace_root: PathBuf, merge_policy: MergePolicy, specs: Vec<WorkItemSpec>, max_concurrency: Option<usize>,
        sources: WorkerSources,
    ) -> Result<(OrchestrationRun, Vec<WorkItem>), String> {
        if specs.is_empty() { return Err("at least one work item is required".into()); }
        let workspace_root = nola_tools::canonicalize_clean(&workspace_root).ok().filter(|dir| dir.is_dir())
            .ok_or_else(|| format!("workspace folder not found: {}", workspace_root.display()))?;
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
                .map(nola_engine::subagents::parse_reasoning_effort).transpose()?;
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
            if prompt.trim().is_empty() { return Err(format!("work item '{item_id}' has no prompt")); }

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
                state: WorkItemState::default(),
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
            title: if title.trim().is_empty() { items[0].title.clone() } else { title.trim().to_string() },
            workspace_root: workspace_root.display().to_string(), merge_policy,
            max_concurrency: max_concurrency.map(|v| v.clamp(1, 64)),
            status: OrchestrationRunStatus::Running,
            work_item_ids: items.iter().map(|i| i.id.clone()).collect(),
            created_at_ms: now, updated_at_ms: now,
        };
        let owner = store.with_write_tx(|tx| {
            for item in &mut items { put_item(tx, item)?; }
            tx.put_module_record(KIND_ORCHESTRATION_RUN, &run.id, &run)?;
            claim_run(tx, &run.id)
        }).map_err(plain)?;
        self.start_scheduler(store, run_id, owner, sources);
        Ok((run, items))
    }

    fn start_scheduler(&'static self, store: &Store, run_id: String, owner: Value, sources: WorkerSources) {
        if keeper::hand_over(store, &run_id, &owner) { return; }
        let cancel = self.accept(&run_id, owner.clone());
        let store = store.clone();
        std::thread::spawn(move || self.run_scheduler_loop(store, run_id, owner, cancel, sources));
    }

    /// The flag that stops a specific owner generation of a run in this process.
    fn accept(&self, run_id: &str, owner: Value) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.run_cancels.lock().unwrap_or_else(|e| e.into_inner()).insert(run_id.to_owned(), (owner, Arc::clone(&cancel)));
        cancel
    }

    /// This program ends: stop its agents now and say why, so that nothing works on
    /// unseen and every task can be continued later.
    pub(crate) fn close(&self, store: &Store) {
        let ours = || self.run_cancels.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut stopping = Vec::new();
        for (id, (registered_owner, cancel)) in ours() {
            // A run of another database is not ours to end.
            let Ok(Some(owner)) = store.get_kv(&owner_key(&id)) else { continue };
            if owner != registered_owner { continue; }
            // Mark cancelled while preserving owner_key until workers actually exit and Ownership::drop cleans it up,
            // so concurrent follow-ups see RunIsStopping instead of racing in the same worktree.
            if let Err(error) = stop_persisted_run_preserving_owner(store, &id, &owner) {
                eprintln!("nola: could not stop {id}: {error}");
            }
            cancel.store(true, Ordering::Relaxed);
            stopping.push((id, owner));
        }
        notify_scheduler();
        let deadline = Instant::now() + STOPPING_GRACE;
        while Instant::now() < deadline && { let left = ours(); stopping.iter().any(|(id, _)| left.contains_key(id)) } {
            wait_for_change(current_epoch(), Duration::from_millis(50));
        }
        // Give up what is left, but no run that another program has taken over.
        for (id, owner) in stopping {
            let key = owner_key(&id);
            let _ = store.with_write_tx(|tx| if tx.get_kv(&key)?.as_ref() == Some(&owner) { tx.delete_kv(&key).map(|_| ()) } else { Ok(()) });
        }
    }

    /// Runs with their items, newest first, ready to be shown.
    pub(crate) fn list_runs(&self, store: &Store, scope: RunScope<'_>, locale: TuiLocale) -> Vec<Value> {
        let mut runs: Vec<OrchestrationRun> = match scope.conversation {
            Some(id) => store.list_module_records_matching(KIND_ORCHESTRATION_RUN, "$.conversation_id", &[id]),
            None => store.list_module_records(KIND_ORCHESTRATION_RUN),
        }.unwrap_or_default();
        if let Some(folder) = scope.workspace {
            let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
            // A run in a part of the project belongs to the project, and the other way round.
            runs.retain(|run| {
                let root = Path::new(&run.workspace_root);
                let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
                root.starts_with(&folder) || folder.starts_with(&root)
            });
        }
        if runs.is_empty() { return Vec::new(); }
        if runs.iter().any(|run| is_abandoned(store, run)) {
            recover_interrupted_runs(store);
            for run in &mut runs { if let Some(stored) = self.get_run(store, &run.id) { *run = stored; } }
        }
        runs.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        let work: Vec<WorkItem> = if scope.conversation.is_some() || scope.workspace.is_some() {
            let ids: Vec<_> = runs.iter().map(|r| r.id.as_str()).collect();
            store.list_module_records_matching(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &ids)
        } else {
            store.list_module_records(KIND_ORCHESTRATION_WORK_ITEM)
        }.unwrap_or_default();
        let mut grouped = HashMap::<String, Vec<WorkItem>>::new();
        for item in work { grouped.entry(item.run_id.clone()).or_default().push(item); }
        runs.into_iter().map(|run| {
            let mut items = grouped.remove(&run.id).unwrap_or_default();
            in_dispatch_order(&run, &mut items);
            view::present(&run, &items, locale)
        }).collect()
    }

    pub fn get_run(&self, store: &Store, run_id: &str) -> Option<OrchestrationRun> {
        store.get_module_record(KIND_ORCHESTRATION_RUN, run_id).ok().flatten()
    }

    pub fn get_work_item(&self, store: &Store, work_id: &str) -> Option<WorkItem> {
        store.get_module_record(KIND_ORCHESTRATION_WORK_ITEM, work_id).ok().flatten()
    }

    pub fn list_work_items_for_run(&self, store: &Store, run_id: &str) -> Vec<WorkItem> {
        store.with_read_snapshot(|view| load_run_items(view, &load_run(view, run_id)?)).unwrap_or_default()
    }

    pub(crate) fn get_run_detail(&self, store: &Store, run_id: &str, locale: TuiLocale) -> Option<Value> {
        let mut run = self.get_run(store, run_id)?;
        if is_abandoned(store, &run) {
            recover_interrupted_runs(store);
            run = self.get_run(store, run_id)?;
        }
        Some(view::present(&run, &self.list_work_items_for_run(store, run_id), locale))
    }

    /// Wait until the run ends or the time is up. True when it is still running.
    pub fn await_run(&self, store: &Store, run_id: &str, timeout_secs: u64, cancel: Option<&AtomicBool>) -> Result<(OrchestrationRun, Vec<WorkItem>, bool), String> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(1, 600));
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("await_run cancelled".into()); }
            let epoch = current_epoch();
            let (run, items) = store.with_read_snapshot(|view| {
                let run = load_run(view, run_id)?;
                let items = load_run_items(view, &run)?;
                Ok((run, items))
            }).map_err(plain)?;
            let now = Instant::now();
            let running = run.status == OrchestrationRunStatus::Running;
            if !running || now >= deadline { return Ok((run, items, running)); }
            let slice = Duration::from_millis(if cancel.is_some() { 200 } else { 1000 });
            wait_for_change(epoch, deadline.saturating_duration_since(now).min(slice));
        }
    }

    pub fn cancel_run(&self, store: &Store, run_id: &str) -> Result<Value, String> {
        let (run, cancelled_owner) = stop_persisted_run_with_owner(store, run_id).map_err(plain)?
            .ok_or_else(|| format!("orchestration run '{run_id}' not found"))?;
        if let Some(expected_owner) = cancelled_owner {
            if let Some((registered_owner, flag)) = self.run_cancels.lock().unwrap_or_else(|e| e.into_inner()).get(run_id) {
                if registered_owner == &expected_owner {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
        notify_scheduler();
        Ok(json!({"ok": true, "run": run}))
    }

    /// Send another instruction to the agent of a finished or stopped item. It runs
    /// under the same scheduler as every other item, also while its run is active.
    pub fn send_followup(&'static self, store: &Store, work_id: &str, prompt: &str) -> Result<WorkItem, String> {
        let prompt = prompt.trim();
        if prompt.is_empty() { return Err("the follow-up has no text".into()); }
        let deadline = Instant::now() + STOPPING_GRACE;
        loop {
            let epoch = current_epoch();
            let queued = {
                // A merge must not remove the copy this follow-up is about to use.
                let _merging = workspace::merge_guard(store);
                store.with_write_tx(|tx| Self::queue_followup(tx, work_id, prompt)).map_err(plain)?
            };
            match queued {
                Followup::Queued(item, owner) => {
                    if let Some(owner) = owner { self.start_scheduler(store, item.run_id.clone(), owner, WorkerSources::default()); }
                    notify_scheduler();
                    settle_notifications(store, &item.run_id);
                    return Ok(item);
                }
                Followup::RunIsStopping if Instant::now() < deadline => wait_for_change(epoch, Duration::from_millis(100)),
                Followup::RunIsStopping => return Err("this run is still stopping. Try again in a moment".into()),
            }
        }
    }

    fn queue_followup(tx: &StoreTx<'_>, work_id: &str, prompt: &str) -> Result<Followup, StoreError> {
        let Some(mut item) = tx.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, work_id)? else {
            return refuse(format!("work item '{work_id}' not found"));
        };
        match item.status {
            WorkItemStatus::Queued | WorkItemStatus::WaitingQuota => return refuse("this task has not started yet"),
            WorkItemStatus::Running | WorkItemStatus::Verifying => return refuse("this task is still running. Wait for it, or cancel the run first"),
            WorkItemStatus::Discarded => return refuse("this task was discarded. Dispatch a new one"),
            _ => {}
        }
        let mut run = load_run(tx, &item.run_id)?;
        let owner = tx.get_kv(&owner_key(&run.id))?;
        if owner.is_some() && run.status != OrchestrationRunStatus::Running { return Ok(Followup::RunIsStopping); }
        let items = load_run_items(tx, &run)?;
        if let Some(missing) = items.iter().find(|dep| item.depends_on.contains(&dep.id) && !dep.status.is_dependency_satisfied()) {
            return refuse(format!("it depends on '{}', which has no result. Continue that task first", missing.title));
        }
        item.status = WorkItemStatus::Queued;
        item.verify_output = None;
        item.error = None;
        item.finished_at_ms = None;
        item.state.followup = Some(prompt.to_owned());
        item.state.attempts = 0;
        item.state.retry_at_ms = None;
        put_item(tx, &mut item)?;
        for mut dependent in items.iter().filter(|other| {
            other.status == WorkItemStatus::Cancelled && other.error.as_deref() == Some(UPSTREAM_STOPPED)
                && workspace::upstream_of(other, &items).iter().any(|dep| dep.id == item.id)
        }).cloned().collect::<Vec<_>>() {
            dependent.status = WorkItemStatus::Queued;
            dependent.error = None;
            dependent.finished_at_ms = None;
            put_item(tx, &mut dependent)?;
        }
        run.status = OrchestrationRunStatus::Running;
        run.updated_at_ms = now_ms();
        tx.put_module_record(KIND_ORCHESTRATION_RUN, &run.id, &run)?;
        let started = if owner.is_none() { Some(claim_run(tx, &run.id)?) } else { None };
        Ok(Followup::Queued(item, started))
    }

    pub fn inspect_work_diff(&self, store: &Store, work_id: &str) -> Result<WorkDiffReport, String> {
        let item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        let run = self.get_run(store, &item.run_id).ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        workspace::diff_report(Path::new(&run.workspace_root), item)
    }

    pub fn merge_work_branch(&self, store: &Store, work_id: &str) -> Result<WorkItem, String> {
        let _merging = workspace::merge_guard(store);
        let mut item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
        if !matches!(item.status, WorkItemStatus::ReadyToMerge | WorkItemStatus::Completed) {
            return Err(format!("work item '{work_id}' is not ready to merge (status: {:?})", item.status));
        }
        let run = self.get_run(store, &item.run_id).ok_or_else(|| format!("run '{}' not found", item.run_id))?;
        let root = Path::new(&run.workspace_root);
        workspace::merge(root, &mut item)?;
        item = update_item(store, work_id, |stored| { *stored = item; Ok(()) })?;
        item = self.finish_merge(store, root, item);
        settle_notifications(store, &item.run_id);
        Ok(item)
    }

    /// Remove the copy of a merged item, and settle the items whose work came in with it.
    fn finish_merge(&self, store: &Store, root: &Path, merged: WorkItem) -> WorkItem {
        let settle = |mut item: WorkItem| {
            workspace::release(root, &mut item);
            update_item(store, &item.id, |stored| {
                stored.status = WorkItemStatus::Merged;
                stored.error = None;
                (stored.worktree_path, stored.branch, stored.state) = (item.worktree_path.clone(), item.branch.clone(), item.state.clone());
                Ok(())
            }).unwrap_or(item)
        };
        for other in self.list_work_items_for_run(store, &merged.run_id) {
            if other.id != merged.id && workspace::already_in_workspace(root, &other) { settle(other); }
        }
        settle(merged)
    }

    pub fn discard_work_branch(&self, store: &Store, work_id: &str) -> Result<WorkItem, String> {
        let deadline = Instant::now() + STOPPING_GRACE;
        loop {
            let epoch = current_epoch();
            let still_stopping = {
                let _merging = workspace::merge_guard(store);
                let mut item = self.get_work_item(store, work_id).ok_or_else(|| format!("work item '{work_id}' not found"))?;
                match item.status {
                    WorkItemStatus::Queued | WorkItemStatus::WaitingQuota | WorkItemStatus::Running | WorkItemStatus::Verifying =>
                        return Err(format!("cannot discard active work item '{work_id}' while {:?}; cancel the run first", item.status)),
                    WorkItemStatus::Merged => return Err("this result is already in the workspace. Undo it with Git instead".into()),
                    _ => {}
                }
                let run = self.get_run(store, &item.run_id).ok_or_else(|| format!("run '{}' not found", item.run_id))?;
                let has_active_stopping_owner = run.status != OrchestrationRunStatus::Running
                    && store
                        .get_kv(&owner_key(&run.id))
                        .ok()
                        .flatten()
                        .is_some_and(|owner| crate::daemon::host_worker_alive(&owner) != Some(false));
                if has_active_stopping_owner {
                    true
                } else {
                    let items = self.list_work_items_for_run(store, &item.run_id);
                    if let Some(user) = items.iter().find(|other| workspace::builds_on(&item, other, &items)) {
                        return Err(format!("'{}' builds on this result. Merge or discard that task first", user.title));
                    }
                    workspace::release(Path::new(&run.workspace_root), &mut item);
                    let item = update_item(store, work_id, |stored| {
                        stored.status = WorkItemStatus::Discarded;
                        (stored.worktree_path, stored.branch, stored.state) = (item.worktree_path.clone(), item.branch.clone(), item.state.clone());
                        Ok(())
                    })?;
                    settle_notifications(store, &item.run_id);
                    return Ok(item);
                }
            };
            if still_stopping && Instant::now() < deadline {
                wait_for_change(epoch, Duration::from_millis(100));
            } else {
                return Err("this run is still stopping. Try again in a moment".into());
            }
        }
    }
}

/// Stop the active runs of deleted conversations. Finished results stay, so nothing unmerged is lost.
pub(crate) fn stop_runs_of(store: &Store, conversations: &[String]) {
    let owners: Vec<&str> = conversations.iter().map(String::as_str).collect();
    let runs = store.list_module_records_matching::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, "$.conversation_id", &owners).unwrap_or_default();
    for run in runs.iter().filter(|run| run.status == OrchestrationRunStatus::Running) {
        if let Err(error) = ExternalAgentOrchestrator::global().cancel_run(store, &run.id) { eprintln!("nola: could not stop {}: {error}", run.id); }
    }
}

/// Files the workers of a run cannot see: they start from the last commit.
pub fn uncommitted_files_for(run: &OrchestrationRun, items: &[WorkItem]) -> Vec<String> {
    let checks_out = |item: &WorkItem| item.workspace_mode == WorkspaceMode::Worktree
        && !matches!(item.isolation.as_deref(), Some("cow" | "reflink" | "cow_reflink" | "layerfs" | "layer_fs"));
    if items.iter().any(checks_out) { workspace::uncommitted_files(Path::new(&run.workspace_root)) } else { Vec::new() }
}

pub(crate) fn background_task_summaries(
    view: &StoreSnapshot<'_>, conversation_id: &str, locale: Option<TuiLocale>,
) -> Result<Vec<BackgroundTaskSummary>, nola_store::StoreError> {
    let mut runs = view.conversation_records::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &[conversation_id])?;
    runs.retain(|r| r.conversation_id.as_deref().is_some_and(|owner| nola_types::same_session_id(owner, conversation_id)));
    if runs.is_empty() { return Ok(Vec::new()); }
    runs.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    let owners: Vec<_> = runs.iter().map(|run| run.id.as_str()).collect();
    let place: HashMap<&str, usize> = runs.iter().flat_map(|run| &run.work_item_ids).enumerate().map(|(at, id)| (id.as_str(), at)).collect();
    let mut items = view.list_module_records_matching::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, "$.run_id", &owners)?;
    items.retain(|item| place.contains_key(item.id.as_str()));
    items.sort_by_key(|item| place[item.id.as_str()]);
    let mut shown = locale.map_or_else(Vec::new, |locale| view::listed(&runs, &items, locale)).into_iter();
    Ok(items.into_iter()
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
                active_tool: item.state.active_tool, steps: item.state.steps,
                parent_task_id: Some(item.run_id), child_session_id: item.external_session_id,
                worktree_path: item.worktree_path, branch: item.branch,
                execution_backend: Some(item.backend), resolved_model: item.model,
                reasoning_effort: item.reasoning_effort, updated_at_ms: item.updated_at_ms, actions: Vec::new(), view: shown.next(),
            }
        }).collect())
}
