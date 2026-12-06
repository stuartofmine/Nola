// SPDX-License-Identifier: Apache-2.0
//! Real Subagent & Expert Delegation Runtime (`SubagentManager`):
//! Spawns actual child `AgentEngine` executions (foreground or background threads),
//! supports Condvar-signaled parallel `wait` (`any` / `all`), isolated Git worktrees,
//! stall watchdog timeouts, crash/orphan reconciliation, reactive parent inbox delivery,
//! and full custom `ToolRegistry` inheritance.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, CapabilityDomain, ExpertPeer, FrozenSystemBlock, HostCapabilities,
    ModelRouteConfig, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::catalog::ForceToolSet;
use crate::hooks::HookRunner;
use crate::loop_runner::{
    AgentEngine, AgentEvent, AgentRunConfig, ModelCaller, SourceDeliveryCheck,
};
use crate::middleware::ApprovalCallback;
use crate::policy::EffectivePolicy;

const MAX_CONCURRENT_SUBAGENTS: usize = 8;
const MAX_RETAINED_FINISHED_SUBAGENTS: usize = 64;
const DEFAULT_SUBAGENT_TIMEOUT_SECS: u64 = 600;

/// Optional factory creating a child subagent's `ToolRegistry` for its workspace
/// (enabling full inheritance of MCP, memory, and module tools).
pub type SubagentToolFactory = Arc<dyn Fn(&Path) -> ToolRegistry + Send + Sync>;

/// Optional live observer invoked whenever a subagent spawns, advances a tool step,
/// requests cancellation, or reaches a terminal status.
pub type SubagentObserver = Arc<dyn Fn(SubagentTaskSnapshot) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitMode {
    Any,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Stopped,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentTaskSnapshot {
    pub task_id: String,
    pub role: String,
    pub session_id: String,
    pub status: TaskStatus,
    #[serde(default)]
    pub cancelling: bool,
    pub output: String,
    pub error: Option<String>,
    pub steps: usize,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_summary: Option<String>,
}

/// Optional extended options for spawning a subagent.
#[derive(Debug, Clone, Default)]
pub struct SubagentSpawnOptions {
    pub model_override: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub worktree: bool,
    pub timeout_secs: Option<u64>,
}

/// Per-parent-session execution configuration isolated by `parent_session_id`.
/// Prevents cross-conversation policy/route/hook/callback leakage when multiple
/// conversations share one `SubagentManager`.
#[derive(Clone)]
pub struct ParentSessionConfig {
    pub route: ModelRouteConfig,
    pub policy: EffectivePolicy,
    pub hooks: HookRunner,
    pub parent_cancel: Option<Arc<AtomicBool>>,
    pub approval_callback: Option<ApprovalCallback>,
    pub tool_factory: Option<SubagentToolFactory>,
}

struct SubagentEntry {
    snapshot: Mutex<SubagentTaskSnapshot>,
    cancel: Arc<AtomicBool>,
    deleted: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
    worktree_cleaned: Arc<Once>,
    inbox: Arc<Mutex<Vec<String>>>,
    repo_root: PathBuf,
    worktree_path: Option<PathBuf>,
    branch: Option<String>,
}

/// Manages real child subagent executions backed by `AgentEngine`.
pub struct SubagentManager {
    store: Store,
    caller: Arc<dyn ModelCaller>,
    base_route: Mutex<Option<ModelRouteConfig>>,
    base_policy: Mutex<Option<EffectivePolicy>>,
    base_hooks: Mutex<HookRunner>,
    parent_cancel: Mutex<Option<Arc<AtomicBool>>>,
    parent_configs: Arc<Mutex<HashMap<String, ParentSessionConfig>>>,
    parent_inboxes: Arc<Mutex<HashMap<String, Arc<Mutex<Vec<String>>>>>>,
    default_parent_inbox: Arc<Mutex<Option<Arc<Mutex<Vec<String>>>>>>,
    approval_callback: Mutex<Option<ApprovalCallback>>,
    tool_factory: Mutex<Option<SubagentToolFactory>>,
    source_delivery_check: Mutex<Option<SourceDeliveryCheck>>,
    observer: Mutex<Option<SubagentObserver>>,
    tasks: Mutex<BTreeMap<String, Arc<SubagentEntry>>>,
    reserved_slots: AtomicUsize,
    completion_signal: Arc<(Mutex<u64>, Condvar)>,
}

impl SubagentManager {
    pub fn new(store: Store, caller: Arc<dyn ModelCaller>) -> Self {
        Self {
            store,
            caller,
            base_route: Mutex::new(None),
            base_policy: Mutex::new(None),
            base_hooks: Mutex::new(HookRunner::default()),
            parent_cancel: Mutex::new(None),
            parent_configs: Arc::new(Mutex::new(HashMap::new())),
            parent_inboxes: Arc::new(Mutex::new(HashMap::new())),
            default_parent_inbox: Arc::new(Mutex::new(None)),
            approval_callback: Mutex::new(None),
            tool_factory: Mutex::new(None),
            source_delivery_check: Mutex::new(None),
            observer: Mutex::new(None),
            tasks: Mutex::new(BTreeMap::new()),
            reserved_slots: AtomicUsize::new(0),
            completion_signal: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    /// Attach or replace the backing store used to persist durable subagent snapshots.
    pub fn with_store(mut self, store: Store) -> Self {
        self.store = store;
        self
    }

    /// Attach a default fallback parent inbox that receives structured completion notifications
    /// whenever a background subagent finishes, fails, or stops and no per-parent inbox is registered.
    pub fn with_parent_inbox(self, inbox: Arc<Mutex<Vec<String>>>) -> Self {
        *self.default_parent_inbox.lock().unwrap() = Some(inbox);
        self
    }

    /// Replace or clear the default fallback reactive parent inbox on a shared `SubagentManager`.
    pub fn set_parent_inbox(&self, inbox: Option<Arc<Mutex<Vec<String>>>>) {
        *self.default_parent_inbox.lock().unwrap() = inbox;
    }

    /// Register a per-parent completion notification inbox keyed by `parent_session_id`.
    pub fn set_parent_inbox_for(&self, parent_session_id: &str, inbox: Arc<Mutex<Vec<String>>>) {
        self.parent_inboxes
            .lock()
            .unwrap()
            .insert(parent_session_id.to_string(), inbox);
    }

    /// Remove a previously registered per-parent completion notification inbox.
    pub fn clear_parent_inbox_for(&self, parent_session_id: &str) {
        self.parent_inboxes.lock().unwrap().remove(parent_session_id);
    }

    /// Attach a tool registry factory so spawned subagents inherit MCP/memory/module tools.
    pub fn with_tool_factory(self, factory: SubagentToolFactory) -> Self {
        *self.tool_factory.lock().unwrap() = Some(factory);
        self
    }

    /// Replace or clear the child tool registry factory on a shared `SubagentManager`.
    pub fn set_tool_factory(&self, factory: Option<SubagentToolFactory>) {
        *self.tool_factory.lock().unwrap() = factory;
    }

    /// Attach a source-delivery authorization check propagated into every child `AgentEngine`.
    pub fn with_source_delivery_check(self, check: SourceDeliveryCheck) -> Self {
        *self.source_delivery_check.lock().unwrap() = Some(check);
        self
    }

    /// Replace or clear the child source-delivery authorization check on a shared `SubagentManager`.
    pub fn set_source_delivery_check(&self, check: Option<SourceDeliveryCheck>) {
        *self.source_delivery_check.lock().unwrap() = check;
    }

    /// Attach or clear a live observer receiving `SubagentTaskSnapshot` updates on spawn,
    /// tool/step progress, cancellation, and completion.
    pub fn set_observer(&self, observer: Option<SubagentObserver>) {
        *self.observer.lock().unwrap() = observer;
    }

    fn emit_observer_snapshot(&self, snap: &SubagentTaskSnapshot) {
        if let Some(obs) = self.observer.lock().unwrap().clone() {
            obs(snap.clone());
        }
    }

    /// Bind active parent route & policy before spawning child agents.
    pub fn configure_parent(&self, route: ModelRouteConfig, policy: EffectivePolicy) {
        *self.base_route.lock().unwrap() = Some(route);
        *self.base_policy.lock().unwrap() = Some(policy);
    }

    /// Register an isolated per-parent execution configuration keyed by `parent_session_id`.
    /// When present, `spawn_with_full_options` resolves route, policy, hooks, cancel flag,
    /// approval callback, and tool factory from this map instead of the legacy global fields.
    pub fn configure_parent_for(&self, parent_session_id: &str, cfg: ParentSessionConfig) {
        self.parent_configs
            .lock()
            .unwrap()
            .insert(parent_session_id.to_string(), cfg);
    }

    /// Clear per-parent execution configuration and completion notification inbox for `parent_session_id`.
    pub fn clear_parent_for(&self, parent_session_id: &str) {
        self.parent_configs.lock().unwrap().remove(parent_session_id);
        self.parent_inboxes.lock().unwrap().remove(parent_session_id);
    }

    /// Bind parent hooks and cancellation signal so subagents inherit security hooks and abort on parent cancel.
    pub fn configure_runtime(&self, hooks: HookRunner, parent_cancel: Option<Arc<AtomicBool>>) {
        *self.base_hooks.lock().unwrap() = hooks;
        *self.parent_cancel.lock().unwrap() = parent_cancel;
    }

    /// Attach an interactive approval callback inherited by child subagents in builder style.
    pub fn with_approval_callback(self, approval: ApprovalCallback) -> Self {
        *self.approval_callback.lock().unwrap() = Some(approval);
        self
    }

    /// Replace or clear the interactive approval callback forwarded to spawned child subagents.
    pub fn set_approval_callback(&self, approval: Option<ApprovalCallback>) {
        *self.approval_callback.lock().unwrap() = approval;
    }

    /// Reconcile stale `"running"` `durable_task` records in SQLite left over from a prior
    /// process crash/restart by marking them `TaskStatus::Interrupted`.
    pub fn reconcile_orphaned_tasks(&self) -> usize {
        let active_ids: Vec<String> = self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(id, e)| {
                (e.snapshot.lock().unwrap().status == TaskStatus::Running).then_some(id.clone())
            })
            .collect();
        let records = self
            .store
            .list_module_records::<SubagentTaskSnapshot>("durable_task")
            .unwrap_or_default();
        let mut reconciled = 0usize;
        for mut snap in records {
            if snap.status == TaskStatus::Running && !active_ids.contains(&snap.task_id) {
                snap.status = TaskStatus::Interrupted;
                snap.cancelling = false;
                snap.ended_at_ms.get_or_insert_with(now_ms);
                if snap.error.is_none() {
                    snap.error = Some("task interrupted after process restart or crash".into());
                }
                if self
                    .store
                    .put_module_record("durable_task", &snap.task_id, &snap)
                    .is_ok()
                {
                    reconciled += 1;
                }
            }
        }
        reconciled
    }

    pub fn spawn(
        self: &Arc<Self>,
        ctx: &ToolContext,
        role: String,
        system_prompt: String,
        task_prompt: String,
        background: bool,
        max_steps: usize,
    ) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_full_options(
            ctx,
            role,
            system_prompt,
            task_prompt,
            background,
            max_steps,
            SubagentSpawnOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_options(
        self: &Arc<Self>,
        ctx: &ToolContext,
        role: String,
        system_prompt: String,
        task_prompt: String,
        background: bool,
        max_steps: usize,
        model_override: Option<String>,
        allowed_tools: Option<Vec<String>>,
    ) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_full_options(
            ctx,
            role,
            system_prompt,
            task_prompt,
            background,
            max_steps,
            SubagentSpawnOptions {
                model_override,
                allowed_tools,
                worktree: false,
                timeout_secs: None,
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_full_options(
        self: &Arc<Self>,
        ctx: &ToolContext,
        role: String,
        system_prompt: String,
        task_prompt: String,
        background: bool,
        max_steps: usize,
        options: SubagentSpawnOptions,
    ) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_reasoning(ctx, role, system_prompt, task_prompt, background, max_steps, options, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_reasoning(
        self: &Arc<Self>,
        ctx: &ToolContext,
        role: String,
        system_prompt: String,
        task_prompt: String,
        background: bool,
        max_steps: usize,
        options: SubagentSpawnOptions,
        reasoning_effort: Option<&str>,
        expert_settings: Option<&Value>,
    ) -> Result<SubagentTaskSnapshot, String> {
        let per_parent_cfg = if ctx.session_id.trim().is_empty() {
            None
        } else {
            self.parent_configs
                .lock()
                .unwrap()
                .get(&ctx.session_id)
                .cloned()
        };
        let (mut route, policy, hooks, parent_cancel, approval_callback, tool_factory) =
            if let Some(cfg) = per_parent_cfg {
                // Background subagents own an independent cancel token: a foreground Esc/Ctrl+C on
                // the parent turn must not kill them (only an explicit stop/task_control does).
                let parent_cancel = if background { None } else { cfg.parent_cancel };
                let tool_factory = cfg
                    .tool_factory
                    .or_else(|| self.tool_factory.lock().unwrap().clone());
                (
                    cfg.route,
                    cfg.policy,
                    cfg.hooks,
                    parent_cancel,
                    cfg.approval_callback,
                    tool_factory,
                )
            } else {
                let route = self
                    .base_route
                    .lock()
                    .unwrap()
                    .clone()
                    .ok_or_else(|| {
                        "parent model route is not configured for subagent spawning".to_string()
                    })?;
                let policy = self
                    .base_policy
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(EffectivePolicy {
                        profile: ctx.permission_profile,
                        workspace_trusted: false,
                        network_allowed: ctx.network_allowed,
                        rules: Vec::new(),
                        plan_mode: false,
                    });
                let hooks = self.base_hooks.lock().unwrap().clone();
                // Background subagents own an independent cancel token: a foreground Esc/Ctrl+C on the
                // parent turn must not kill them (only an explicit stop/task_control does).
                let parent_cancel = if background {
                    None
                } else {
                    self.parent_cancel.lock().unwrap().clone()
                };
                let approval_callback = self.approval_callback.lock().unwrap().clone();
                let tool_factory = self.tool_factory.lock().unwrap().clone();
                (
                    route,
                    policy,
                    hooks,
                    parent_cancel,
                    approval_callback,
                    tool_factory,
                )
            };
        let caller = crate::expert_executor::resolve(
            &self.caller, &self.store, &mut route, expert_settings, options.model_override.as_deref(),
            ctx.network_allowed && policy.network_allowed,
        )?;
        if let Some(effort) = reasoning_effort {
            route.reasoning_effort = Some(effort.to_owned());
            route.capabilities.reasoning = true;
        }
        let notify_parent_inboxes = Arc::clone(&self.parent_inboxes);
        let notify_default_inbox = Arc::clone(&self.default_parent_inbox);

        struct SlotReservationGuard<'a> {
            mgr: &'a SubagentManager,
            active: bool,
        }
        impl Drop for SlotReservationGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    self.mgr.reserved_slots.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }

        let (mut slot_guard, task_id) = {
            let tasks_guard = self.tasks.lock().unwrap();
            let active_count = tasks_guard
                .values()
                .filter(|e| e.snapshot.lock().unwrap().status == TaskStatus::Running)
                .count();
            if active_count + self.reserved_slots.load(Ordering::SeqCst) >= MAX_CONCURRENT_SUBAGENTS {
                return Err(format!(
                    "maximum {MAX_CONCURRENT_SUBAGENTS} concurrent subagents reached"
                ));
            }
            self.reserved_slots.fetch_add(1, Ordering::SeqCst);
            let mut candidate = String::new();
            for _ in 0..16 {
                let raw = new_id().replace('-', "");
                let suffix: String = raw.chars().take(12).collect();
                let id = format!("task_{suffix}");
                if !tasks_guard.contains_key(&id) {
                    candidate = id;
                    break;
                }
            }
            if candidate.is_empty() {
                candidate = format!("task_{}", new_id().replace('-', ""));
            }
            (
                SlotReservationGuard {
                    mgr: self,
                    active: true,
                },
                candidate,
            )
        };
        let session_id = format!("sub_{task_id}");

        if !ctx.session_id.trim().is_empty() {
            nola_store::conversation_access::bind_child(&self.store, &session_id, &ctx.session_id)
                .map_err(|e| format!("Could not bind expert conversation: {e}"))?;
        }

        // Optional isolated Git worktree creation when workspace is a git repo
        let (worktree_path, branch) = if options.worktree && is_git_repo(&ctx.workspace_root) {
            let (wt_path, br) = create_task_worktree(&ctx.workspace_root, &task_id)?;
            (Some(wt_path), Some(br))
        } else {
            (None, None)
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let parent_session_id = if ctx.session_id.trim().is_empty() {
            None
        } else {
            Some(ctx.session_id.clone())
        };
        let parent_task_id = parent_session_id
            .as_deref()
            .and_then(|sid| sid.strip_prefix("sub_"))
            .filter(|id| id.starts_with("task_"))
            .map(ToOwned::to_owned);
        let prompt_summary = {
            let compact: String = task_prompt
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if compact.is_empty() {
                None
            } else {
                let mut truncated: String = compact.chars().take(140).collect();
                if compact.chars().count() > 140 {
                    truncated.push('…');
                }
                Some(truncated)
            }
        };
        let initial_snap = SubagentTaskSnapshot {
            task_id: task_id.clone(),
            role: role.clone(),
            session_id: session_id.clone(),
            status: TaskStatus::Running,
            cancelling: false,
            output: String::new(),
            error: None,
            steps: 0,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            worktree_path: worktree_path.as_ref().map(|p| p.display().to_string()),
            branch: branch.clone(),
            parent_session_id,
            parent_task_id,
            prompt_summary,
            model: Some(route.model.clone()),
            active_tool: None,
            last_event_summary: Some("Starting".into()),
        };
        let _ = self
            .store
            .put_module_record("durable_task", &task_id, &initial_snap);
        self.emit_observer_snapshot(&initial_snap);
        let live_observer = self.observer.lock().unwrap().clone();
        let entry = Arc::new(SubagentEntry {
            snapshot: Mutex::new(initial_snap),
            cancel: Arc::clone(&cancel),
            deleted: Arc::new(AtomicBool::new(false)),
            timed_out: Arc::clone(&timed_out),
            worktree_cleaned: Arc::new(Once::new()),
            inbox: Arc::clone(&inbox),
            repo_root: ctx.workspace_root.clone(),
            worktree_path: worktree_path.clone(),
            branch: branch.clone(),
        });
        {
            let mut tasks_guard = self.tasks.lock().unwrap();
            tasks_guard.insert(task_id.clone(), Arc::clone(&entry));
            slot_guard.active = false;
            self.reserved_slots.fetch_sub(1, Ordering::SeqCst);
            let mut finished: Vec<(i64, String)> = tasks_guard
                .iter()
                .filter_map(|(id, e)| {
                    let s = e.snapshot.lock().unwrap();
                    (s.status != TaskStatus::Running)
                        .then_some((s.ended_at_ms.unwrap_or(s.started_at_ms), id.clone()))
                })
                .collect();
            if finished.len() > MAX_RETAINED_FINISHED_SUBAGENTS {
                finished.sort_by_key(|(ts, _)| *ts);
                let remove_count = finished.len() - MAX_RETAINED_FINISHED_SUBAGENTS;
                for (_, old_id) in finished.into_iter().take(remove_count) {
                    tasks_guard.remove(&old_id);
                }
            }
        }

        // Stall-aware watchdog thread waiting on the shared Condvar (zero busy-wait polling)
        let last_activity = Arc::new(Mutex::new(Instant::now()));
        let timeout_secs = options.timeout_secs.unwrap_or(DEFAULT_SUBAGENT_TIMEOUT_SECS);
        if timeout_secs > 0 {
            let wd_entry = Arc::clone(&entry);
            let wd_signal = Arc::clone(&self.completion_signal);
            let wd_cancel = Arc::clone(&cancel);
            let wd_timed_out = Arc::clone(&timed_out);
            let wd_last_activity = Arc::clone(&last_activity);
            thread::spawn(move || {
                let stall_limit = Duration::from_secs(timeout_secs);
                let max_wall_deadline =
                    Instant::now() + Duration::from_secs(timeout_secs.saturating_mul(3));
                let (lock, cvar) = &*wd_signal;
                let mut seq = lock.lock().unwrap();
                loop {
                    let still_running = wd_entry
                        .snapshot
                        .lock()
                        .map(|s| s.status == TaskStatus::Running)
                        .unwrap_or(false);
                    if !still_running || wd_cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let now = Instant::now();
                    let stall_deadline = *wd_last_activity.lock().unwrap() + stall_limit;
                    let next_deadline = stall_deadline.min(max_wall_deadline);
                    if now >= next_deadline {
                        wd_timed_out.store(true, Ordering::SeqCst);
                        wd_cancel.store(true, Ordering::SeqCst);
                        break;
                    }
                    let (guard, _) = cvar.wait_timeout(seq, next_deadline - now).unwrap();
                    seq = guard;
                }
            });
        }

        let store = self.store.clone();
        let ev_store = self.store.clone();
        let ev_task_id = task_id.clone();
        let persist_store = self.store.clone();
        let persist_task_id = task_id.clone();
        let mut policy = policy;
        let parent_sid_trimmed = ctx.session_id.trim();
        if !parent_sid_trimmed.is_empty() {
            for meta_key in [
                format!("conv_meta:{parent_sid_trimmed}"),
                format!("session_meta:{parent_sid_trimmed}"),
            ] {
                if let Ok(Some(meta)) = self.store.get_kv(&meta_key) {
                    if let Some(raw_prof) = meta
                        .get("permissionProfile")
                        .or_else(|| meta.get("permission_profile"))
                        .and_then(|v| v.as_str())
                    {
                        if let Ok(p) = nola_types::PermissionProfile::parse_strict(raw_prof) {
                            policy.profile = p;
                        }
                        break;
                    }
                }
            }
        }
        let child_ctx = if let Some(ref wt_path) = worktree_path {
            let mut isolated = ToolContext::new(wt_path).with_session_id(session_id.clone());
            isolated.network_allowed = ctx.network_allowed;
            isolated.interactive_user_input = false;
            isolated.permission_profile = policy.profile;
            isolated.sandbox_mode = ctx.sandbox_mode;
            isolated
        } else {
            let mut inherited = ctx.clone().with_session_id(session_id.clone());
            inherited.interactive_user_input = false;
            inherited.permission_profile = policy.profile;
            inherited
        };
        if !parent_sid_trimmed.is_empty() {
            policy.apply_durable_grants(&self.store, parent_sid_trimmed, &child_ctx.workspace_root);
        }
        let child_entry = Arc::clone(&entry);
        let panic_entry = Arc::clone(&entry);
        let ev_last_activity = Arc::clone(&last_activity);
        let signal_done = Arc::clone(&self.completion_signal);
        let allowed_tools = options.allowed_tools;
        let source_delivery_check = *self.source_delivery_check.lock().unwrap();
        let run_child = move || {
            let done_observer = live_observer.clone();
            let unwind_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let mut reg = match &tool_factory {
                    Some(factory) => factory(&child_ctx.workspace_root),
                    None => ToolRegistry::with_builtin_tools(),
                };
                // Named suites are already filtered below. Their deferred tools must be
                // visible even when the expert has no tool_search capability.
                let force_tool_set = match &allowed_tools {
                    Some(names) if !names.iter().any(|name| name == "*") => ForceToolSet::All,
                    _ => ForceToolSet::Auto,
                };
                if let Some(allow) = allowed_tools {
                    let mut filtered = ToolRegistry::default();
                    for spec in reg.all_specs() {
                        if allow.iter().any(|a| a == "*" || a == &spec.schema.name) {
                            if let Some(h) = reg.get(&spec.schema.name) {
                                filtered.register(h);
                            }
                        }
                    }
                    reg = filtered;
                }
                let child_registry = Arc::new(reg);
                let mut engine = AgentEngine::new(store, child_registry, caller);
                if let Some(check) = source_delivery_check {
                    engine = engine.with_source_delivery_check(check);
                }
                if parent_cancel
                    .as_ref()
                    .is_some_and(|pc| pc.load(Ordering::Relaxed))
                {
                    cancel.store(true, Ordering::SeqCst);
                }
                let cfg = AgentRunConfig {
                    session_id: Some(session_id),
                    resume: false,
                    route,
                    frozen_system_blocks: vec![FrozenSystemBlock {
                        id: "subagent_role".into(),
                        text: if system_prompt.trim().is_empty() {
                            format!(
                                "You are a focused Nola subagent acting as '{role}'. \
                                 Complete the delegated task thoroughly and return a concise, verified report."
                            )
                        } else {
                            system_prompt
                        },
                    }],
                    host_capabilities: HostCapabilities {
                        interactive_user_input: false,
                        network_allowed: child_ctx.network_allowed,
                    },
                    policy,
                    hooks,
                    approval: approval_callback,
                    max_steps: if max_steps == 0 { 24 } else { max_steps },
                    force_tool_set,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::clone(&cancel),
                    auto_recall_memory: false,
                    inbox: Some(inbox),
                };
                let parent_c = parent_cancel.clone();
                let child_c = Arc::clone(&cancel);
                let mut child_ctx = child_ctx;
                child_ctx.cancel = Some(Arc::clone(&cancel));
                struct CancelWatcherGuard {
                    state: Arc<(Mutex<bool>, Condvar)>,
                }
                impl Drop for CancelWatcherGuard {
                    fn drop(&mut self) {
                        if let Ok(mut done) = self.state.0.lock() {
                            *done = true;
                        }
                        self.state.1.notify_all();
                    }
                }
                let _cancel_watcher_guard = parent_cancel.as_ref().map(|pc| {
                    let state = Arc::new((Mutex::new(false), Condvar::new()));
                    let watcher_state = Arc::clone(&state);
                    let watcher_parent = Arc::clone(pc);
                    let watcher_child = Arc::clone(&cancel);
                    std::thread::spawn(move || {
                        let (lock, cvar) = &*watcher_state;
                        let mut done = lock.lock().unwrap();
                        while !*done && !watcher_child.load(Ordering::Relaxed) {
                            if watcher_parent.load(Ordering::Relaxed) {
                                watcher_child.store(true, Ordering::SeqCst);
                                break;
                            }
                            let (guard, _) = cvar
                                .wait_timeout(done, Duration::from_millis(15))
                                .unwrap();
                            done = guard;
                        }
                    });
                    CancelWatcherGuard { state }
                });
                let ev_entry = Arc::clone(&child_entry);
                let ev_observer = live_observer.clone();
                let mut last_persisted_at = Instant::now();
                let mut last_persisted_tool: Option<String> = None;
                let run_res = engine.run(&child_ctx, &task_prompt, cfg, |event| {
                    if parent_c.as_ref().is_some_and(|p| p.load(Ordering::Relaxed)) {
                        child_c.store(true, Ordering::SeqCst);
                    }
                    let mut updated_snap: Option<SubagentTaskSnapshot> = None;
                    match event {
                        AgentEvent::SessionStarted { model, session_id } => {
                            let _ = ev_store.append_event(
                                &session_id,
                                "user_message",
                                json!({"id": format!("{session_id}:assignment"), "content": task_prompt}),
                                nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
                            );
                            if let Ok(mut act) = ev_last_activity.lock() {
                                *act = Instant::now();
                            }
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                if !model.is_empty() {
                                    snap.model = Some(model);
                                }
                                snap.last_event_summary = Some("Thinking".into());
                                updated_snap = Some(snap.clone());
                            }
                        }
                        AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } => {
                            if let Ok(mut act) = ev_last_activity.lock() {
                                *act = Instant::now();
                            }
                        }
                        AgentEvent::ToolStarted { name, .. } => {
                            if let Ok(mut act) = ev_last_activity.lock() {
                                *act = Instant::now();
                            }
                            let mut persist_snap = None;
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                snap.steps = snap.steps.saturating_add(1);
                                snap.active_tool = Some(name.clone());
                                snap.last_event_summary = Some(format!("Running {name}"));
                                let tool_changed = snap.active_tool != last_persisted_tool;
                                if snap.status == TaskStatus::Running
                                    && (tool_changed
                                        || last_persisted_at.elapsed()
                                            >= Duration::from_millis(500))
                                {
                                    persist_snap = Some(snap.clone());
                                    last_persisted_at = Instant::now();
                                    last_persisted_tool = snap.active_tool.clone();
                                }
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref snap) = persist_snap {
                                if !ev_entry.deleted.load(Ordering::SeqCst) {
                                    let _ = ev_store.put_module_record(
                                        "durable_task",
                                        &ev_task_id,
                                        snap,
                                    );
                                }
                            }
                        }
                        AgentEvent::ToolFinished {
                            name,
                            is_error,
                            summary,
                            ..
                        } => {
                            if let Ok(mut act) = ev_last_activity.lock() {
                                *act = Instant::now();
                            }
                            let mut persist_snap = None;
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                snap.active_tool = None;
                                let brief: String = summary
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .chars()
                                    .take(72)
                                    .collect();
                                let mark = if is_error { "✗" } else { "✓" };
                                snap.last_event_summary = Some(if brief.is_empty() {
                                    format!("{mark} {name}")
                                } else {
                                    format!("{mark} {name}: {brief}")
                                });
                                let tool_changed = snap.active_tool != last_persisted_tool;
                                if snap.status == TaskStatus::Running
                                    && (tool_changed
                                        || last_persisted_at.elapsed()
                                            >= Duration::from_millis(500))
                                {
                                    persist_snap = Some(snap.clone());
                                    last_persisted_at = Instant::now();
                                    last_persisted_tool = snap.active_tool.clone();
                                }
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref snap) = persist_snap {
                                if !ev_entry.deleted.load(Ordering::SeqCst) {
                                    let _ = ev_store.put_module_record(
                                        "durable_task",
                                        &ev_task_id,
                                        snap,
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                    if let (Some(obs), Some(snap)) = (ev_observer.as_ref(), updated_snap) {
                        obs(snap);
                    }
                });
                let final_snap = match run_res {
                    Ok(res) => {
                        let mut snap = child_entry.snapshot.lock().unwrap().clone();
                        snap.output = res.final_text;
                        snap.steps = res.steps.max(snap.steps);
                        snap.active_tool = None;
                        snap.cancelling = false;
                        if timed_out.load(Ordering::SeqCst) {
                            snap.status = TaskStatus::Failed;
                            snap.error = Some(format!(
                                "subagent exceeded stall watchdog timeout ({timeout_secs}s)"
                            ));
                            snap.last_event_summary = Some("Timed out".into());
                        } else if res.cancelled || cancel.load(Ordering::SeqCst) {
                            snap.status = TaskStatus::Stopped;
                            snap.last_event_summary = Some("Stopped".into());
                        } else if let Some(reason) = res.stop_reason {
                            snap.status = TaskStatus::Failed;
                            snap.error = Some(reason);
                            snap.last_event_summary = Some("Failed".into());
                        } else {
                            snap.status = TaskStatus::Completed;
                            snap.last_event_summary = Some("Completed".into());
                        }
                        snap.ended_at_ms.get_or_insert_with(now_ms);
                        snap
                    }
                    Err(e) => {
                        let mut snap = child_entry.snapshot.lock().unwrap().clone();
                        snap.active_tool = None;
                        snap.cancelling = false;
                        if timed_out.load(Ordering::SeqCst) {
                            snap.status = TaskStatus::Failed;
                            snap.error = Some(format!(
                                "subagent exceeded stall watchdog timeout ({timeout_secs}s)"
                            ));
                            snap.last_event_summary = Some("Timed out".into());
                        } else if cancel.load(Ordering::SeqCst) {
                            snap.status = TaskStatus::Stopped;
                            snap.last_event_summary = Some("Stopped".into());
                        } else {
                            snap.error = Some(e.to_string());
                            snap.status = TaskStatus::Failed;
                            snap.last_event_summary = Some("Failed".into());
                        }
                        snap.ended_at_ms.get_or_insert_with(now_ms);
                        snap
                    }
                };
                final_snap
            }));

            let completed_snap = match unwind_res {
                Ok(snap) => snap,
                Err(payload) => {
                    let panic_msg = payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "subagent task panicked".to_string());
                    let mut snap = panic_entry
                        .snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    snap.cancelling = false;
                    snap.active_tool = None;
                    snap.status = TaskStatus::Failed;
                    snap.error = Some(format!("subagent panic: {panic_msg}"));
                    snap.ended_at_ms.get_or_insert_with(now_ms);
                    snap
                }
            };

            if background {
                let resolved_inbox = match completed_snap.parent_session_id.as_deref() {
                    Some(pid) => notify_parent_inboxes.lock().unwrap().get(pid).cloned(),
                    None => notify_default_inbox.lock().unwrap().clone(),
                };
                if let Some(p_inbox) = resolved_inbox {
                    let preview: String = completed_snap.output.chars().take(400).collect();
                    let notice = json!({
                        "type": "subagent_completed",
                        "task_id": completed_snap.task_id,
                        "role": completed_snap.role,
                        "status": completed_snap.status,
                        "steps": completed_snap.steps,
                        "worktree_path": completed_snap.worktree_path,
                        "branch": completed_snap.branch,
                        "output_preview": preview,
                        "error": completed_snap.error,
                    });
                    if let Ok(mut q) = p_inbox.lock() {
                        q.push(format!(
                            "<subagent_notification>\n{}\n</subagent_notification>",
                            serde_json::to_string(&notice).unwrap_or_default()
                        ));
                    }
                }
            }

            // Atomically publish terminal status in memory AND persist to SQLite under the
            // same snapshot lock so `stop()` can never race and overwrite a terminal record
            // with `Running + cancelling: true`, and `wait_many` observes terminal status only
            // after the parent notification has been enqueued.
            {
                let mut guard = panic_entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                *guard = completed_snap.clone();
                if !panic_entry.deleted.load(Ordering::SeqCst) {
                    let _ = persist_store.put_module_record(
                        "durable_task",
                        &persist_task_id,
                        &*guard,
                    );
                }
            }

            if matches!(
                completed_snap.status,
                TaskStatus::Stopped | TaskStatus::Completed | TaskStatus::Failed
            ) {
                if let (Some(ref wt_path), Some(ref branch)) =
                    (&panic_entry.worktree_path, &panic_entry.branch)
                {
                    cleanup_unmodified_worktree_once(&panic_entry, wt_path, branch);
                }
            }

            if let Some(ref obs) = done_observer {
                obs(completed_snap);
            }

            let (lock, cvar) = &*signal_done;
            let mut seq = lock.lock().unwrap();
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        };

        if background {
            thread::spawn(run_child);
        } else {
            run_child();
        }

        let snap = entry.snapshot.lock().unwrap().clone();
        Ok(snap)
    }

    pub fn list(&self) -> Vec<SubagentTaskSnapshot> {
        let mut by_id: BTreeMap<String, SubagentTaskSnapshot> = self
            .store
            .list_module_records::<SubagentTaskSnapshot>("durable_task")
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.task_id.clone(), s))
            .collect();
        for (id, entry) in self.tasks.lock().unwrap().iter() {
            by_id.insert(id.clone(), entry.snapshot.lock().unwrap().clone());
        }
        let mut items: Vec<SubagentTaskSnapshot> = by_id.into_values().collect();
        items.sort_by(|a, b| {
            a.started_at_ms
                .cmp(&b.started_at_ms)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        items
    }

    /// List all subagent task snapshots belonging to `parent_session_id`.
    pub fn list_for_parent(&self, parent_session_id: &str) -> Vec<SubagentTaskSnapshot> {
        self.list()
            .into_iter()
            .filter(|s| s.parent_session_id.as_deref() == Some(parent_session_id))
            .collect()
    }

    pub fn read(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        if let Some(snap) = self
            .tasks
            .lock()
            .unwrap()
            .get(task_id)
            .map(|e| e.snapshot.lock().unwrap().clone())
        {
            return Ok(snap);
        }
        self.store
            .get_module_record::<SubagentTaskSnapshot>("durable_task", task_id)
            .ok()
            .flatten()
            .ok_or_else(|| format!("unknown task '{task_id}'"))
    }

    pub fn wait(&self, task_id: &str, timeout_ms: u64) -> Result<SubagentTaskSnapshot, String> {
        self.wait_cancellable(task_id, timeout_ms, None)
    }

    pub fn wait_cancellable(
        &self,
        task_id: &str,
        timeout_ms: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<SubagentTaskSnapshot, String> {
        let snaps = self.wait_many_cancellable(
            &[task_id.to_string()],
            WaitMode::All,
            timeout_ms,
            cancel,
        )?;
        snaps
            .into_iter()
            .next()
            .ok_or_else(|| format!("unknown task '{task_id}'"))
    }

    /// Wait on one or more subagent tasks via shared `Condvar` (zero busy-wait polling),
    /// returning when `wait_mode` (`WaitMode::Any` or `WaitMode::All`) is satisfied or `timeout_ms` elapses.
    pub fn wait_many(
        &self,
        task_ids: &[String],
        wait_mode: WaitMode,
        timeout_ms: u64,
    ) -> Result<Vec<SubagentTaskSnapshot>, String> {
        self.wait_many_cancellable(task_ids, wait_mode, timeout_ms, None)
    }

    /// Like `wait_many`, but cooperatively checks `cancel` so parent cancellation wakes
    /// the wait immediately instead of blocking up to `timeout_ms`.
    pub fn wait_many_cancellable(
        &self,
        task_ids: &[String],
        wait_mode: WaitMode,
        timeout_ms: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<SubagentTaskSnapshot>, String> {
        if task_ids.is_empty() {
            return Err("wait requires at least one task_id".into());
        }
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("wait cancelled".into());
        }
        let entries: Vec<Option<Arc<SubagentEntry>>> = {
            let map = self.tasks.lock().unwrap();
            task_ids
                .iter()
                .map(|id| map.get(id).cloned())
                .collect()
        };
        for (id, entry) in task_ids.iter().zip(entries.iter()) {
            if entry.is_none()
                && self
                    .store
                    .get_module_record::<SubagentTaskSnapshot>("durable_task", id)
                    .ok()
                    .flatten()
                    .is_none()
            {
                return Err(format!("unknown task '{id}'"));
            }
        }

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(50, 120_000));
        let (lock, cvar) = &*self.completion_signal;

        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                return Err("wait cancelled".into());
            }
            let observed_seq = *lock.lock().unwrap();
            let snapshots: Vec<SubagentTaskSnapshot> = task_ids
                .iter()
                .zip(entries.iter())
                .map(|(id, entry)| match entry {
                    Some(e) => e.snapshot.lock().unwrap().clone(),
                    None => self
                        .store
                        .get_module_record::<SubagentTaskSnapshot>("durable_task", id)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| SubagentTaskSnapshot {
                            task_id: id.clone(),
                            role: String::new(),
                            session_id: String::new(),
                            status: TaskStatus::Interrupted,
                            cancelling: false,
                            output: String::new(),
                            error: Some("task record missing".into()),
                            steps: 0,
                            started_at_ms: 0,
                            ended_at_ms: Some(now_ms()),
                            worktree_path: None,
                            branch: None,
                            parent_session_id: None,
                            parent_task_id: None,
                            prompt_summary: None,
                            model: None,
                            active_tool: None,
                            last_event_summary: None,
                        }),
                })
                .collect();

            let done = match wait_mode {
                WaitMode::All => snapshots.iter().all(|s| s.status != TaskStatus::Running),
                WaitMode::Any => snapshots.iter().any(|s| s.status != TaskStatus::Running),
            };
            let now = Instant::now();
            if done || now >= deadline {
                return Ok(snapshots);
            }
            let remaining = deadline - now;
            let wait_slice = if cancel.is_some() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
            };
            let seq = lock.lock().unwrap();
            if *seq == observed_seq {
                let _ = cvar.wait_timeout(seq, wait_slice).unwrap();
            }
        }
    }

    pub fn stop(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        let entry = self
            .tasks
            .lock()
            .unwrap()
            .get(task_id)
            .cloned()
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        entry.cancel.store(true, Ordering::SeqCst);
        let cancelling_snap = {
            let mut snap = entry.snapshot.lock().unwrap();
            if snap.status == TaskStatus::Running && snap.ended_at_ms.is_none() {
                snap.cancelling = true;
                snap.last_event_summary = Some("Stopping…".into());
                if !entry.deleted.load(Ordering::SeqCst) {
                    let _ = self
                        .store
                        .put_module_record("durable_task", task_id, &*snap);
                }
                Some(snap.clone())
            } else {
                None
            }
        };
        // Wake the watchdog (and any waiters) immediately so the watchdog exits on cancel.
        {
            let (lock, cvar) = &*self.completion_signal;
            let mut seq = lock.lock().unwrap();
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
        if let Some(ref snap) = cancelling_snap {
            self.emit_observer_snapshot(snap);
        }
        // Wait briefly (up to 300ms) on the Condvar for the worker thread to observe cancellation
        // and seal TaskStatus::Stopped without prematurely overwriting status while still running.
        let deadline = Instant::now() + Duration::from_millis(300);
        let (lock, cvar) = &*self.completion_signal;
        let mut seq = lock.lock().unwrap();
        let snap = loop {
            let snap = entry.snapshot.lock().unwrap().clone();
            let now = Instant::now();
            if snap.ended_at_ms.is_some() || snap.status != TaskStatus::Running || now >= deadline {
                break snap;
            }
            let (guard, _) = cvar.wait_timeout(seq, deadline - now).unwrap();
            seq = guard;
        };
        drop(seq);

        // Only clean up an unmodified worktree if the worker has actually reached a terminal
        // state; if it is still running after the brief wait, let its own completion path clean up.
        if matches!(
            snap.status,
            TaskStatus::Stopped | TaskStatus::Completed | TaskStatus::Failed
        ) {
            if let (Some(ref wt_path), Some(ref branch)) = (&entry.worktree_path, &entry.branch) {
                cleanup_unmodified_worktree_once(&entry, wt_path, branch);
            }
        }
        let _ = entry.timed_out.load(Ordering::Relaxed);
        Ok(snap)
    }

    /// Stop an in-memory running subagent task, or if the task is not in memory (e.g., orphaned
    /// across a process restart), mark a persisted `Running` SQLite `durable_task` record as `Stopped`.
    pub fn stop_or_mark_cancelled(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        let has_in_memory = self.tasks.lock().unwrap().contains_key(task_id);
        if has_in_memory {
            return self.stop(task_id);
        }
        let mut snap = self
            .store
            .get_module_record::<SubagentTaskSnapshot>("durable_task", task_id)
            .ok()
            .flatten()
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if snap.status == TaskStatus::Running {
            snap.status = TaskStatus::Stopped;
            snap.cancelling = false;
            snap.active_tool = None;
            snap.ended_at_ms.get_or_insert_with(now_ms);
            snap.last_event_summary = Some("Stopped".into());
            let _ = self.store.put_module_record("durable_task", task_id, &snap);
            self.emit_observer_snapshot(&snap);
        }
        Ok(snap)
    }

    /// Stop every running subagent task belonging to `parent_session_id`, clear its per-parent
    /// config and inbox, and mark any remaining `Running` SQLite `durable_task` records for
    /// that parent as `Stopped`.
    pub fn stop_all_for_parent(&self, parent_session_id: &str) -> usize {
        self.clear_parent_for(parent_session_id);

        let running_entries: Vec<(String, Arc<SubagentEntry>)> = {
            let guard = self.tasks.lock().unwrap();
            guard
                .iter()
                .filter_map(|(id, entry)| {
                    let snap = entry.snapshot.lock().unwrap();
                    (snap.parent_session_id.as_deref() == Some(parent_session_id)
                        && snap.status == TaskStatus::Running)
                        .then_some((id.clone(), Arc::clone(entry)))
                })
                .collect()
        };

        // Signal all matching running children to cancel concurrently before waiting.
        if !running_entries.is_empty() {
            for (_, entry) in &running_entries {
                entry.cancel.store(true, Ordering::SeqCst);
            }
            let (lock, cvar) = &*self.completion_signal;
            let mut seq = lock.lock().unwrap();
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }

        let mut stopped_ids = std::collections::HashSet::new();
        for (task_id, _) in &running_entries {
            if self.stop(task_id).is_ok() {
                stopped_ids.insert(task_id.clone());
            }
        }

        // Mark any remaining `Running` SQLite `durable_task` records for this parent as `Stopped`.
        let persisted = self
            .store
            .list_module_records::<SubagentTaskSnapshot>("durable_task")
            .unwrap_or_default();
        for mut snap in persisted {
            if snap.parent_session_id.as_deref() == Some(parent_session_id)
                && snap.status == TaskStatus::Running
                && !stopped_ids.contains(&snap.task_id)
            {
                snap.status = TaskStatus::Stopped;
                snap.cancelling = false;
                snap.active_tool = None;
                snap.ended_at_ms.get_or_insert_with(now_ms);
                snap.last_event_summary = Some("Stopped".into());
                if self
                    .store
                    .put_module_record("durable_task", &snap.task_id, &snap)
                    .is_ok()
                {
                    self.emit_observer_snapshot(&snap);
                    stopped_ids.insert(snap.task_id.clone());
                }
            }
        }

        stopped_ids.len()
    }

    /// Evict workers only after the store has committed deletion of the session tree.
    pub fn forget_deleted_parent(&self, parent: &str) {
        self.clear_parent_for(parent);
        self.tasks.lock().unwrap().retain(|_, entry| {
            let owned = entry.snapshot.lock().unwrap().parent_session_id.as_deref() == Some(parent);
            if owned {
                entry.deleted.store(true, Ordering::SeqCst);
                entry.cancel.store(true, Ordering::SeqCst);
            }
            !owned
        });
        let (lock, wake) = &*self.completion_signal;
        let mut seq = lock.lock().unwrap();
        *seq = seq.wrapping_add(1);
        wake.notify_all();
    }

    /// Stop all running subagent tasks for `parent_session_id`, remove them from memory,
    /// and delete all `durable_task` records and child `sub_*` sessions belonging to that parent.
    pub fn cleanup_parent_session(&self, parent_session_id: &str) -> usize {
        {
            let guard = self.tasks.lock().unwrap();
            for entry in guard.values() {
                if entry.snapshot.lock().unwrap().parent_session_id.as_deref()
                    == Some(parent_session_id)
                {
                    entry.deleted.store(true, Ordering::SeqCst);
                    entry.cancel.store(true, Ordering::SeqCst);
                }
            }
        }
        let _ = self.stop_all_for_parent(parent_session_id);

        let mut to_remove: HashMap<String, String> = HashMap::new();
        {
            let mut guard = self.tasks.lock().unwrap();
            let matching_ids: Vec<(String, String)> = guard
                .iter()
                .filter_map(|(id, entry)| {
                    let snap = entry.snapshot.lock().unwrap();
                    let owned = snap.parent_session_id.as_deref() == Some(parent_session_id);
                    if owned {
                        entry.deleted.store(true, Ordering::SeqCst);
                        entry.cancel.store(true, Ordering::SeqCst);
                    }
                    owned.then_some((id.clone(), snap.session_id.clone()))
                })
                .collect();
            for (task_id, child_sid) in matching_ids {
                guard.remove(&task_id);
                to_remove.insert(task_id, child_sid);
            }
        }

        let persisted = self
            .store
            .list_module_records::<SubagentTaskSnapshot>("durable_task")
            .unwrap_or_default();
        for snap in persisted {
            if snap.parent_session_id.as_deref() == Some(parent_session_id) {
                to_remove.entry(snap.task_id).or_insert(snap.session_id);
            }
        }

        let removed_count = to_remove.len();
        for (task_id, child_sid) in to_remove {
            let _ = self.store.delete_module_record("durable_task", &task_id);
            if child_sid.starts_with("sub_") {
                let _ = self.store.delete_session(&child_sid);
            }
        }
        removed_count
    }

    pub fn send_message(&self, task_id: &str, message: String) -> Result<usize, String> {
        let entry = self
            .tasks
            .lock()
            .unwrap()
            .get(task_id)
            .cloned()
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if entry.snapshot.lock().unwrap().status != TaskStatus::Running {
            return Err("task is no longer running".into());
        }
        let mut inbox = entry.inbox.lock().unwrap();
        inbox.push(message);
        Ok(inbox.len())
    }
}

fn is_git_repo(workspace_root: &Path) -> bool {
    Command::new("git")
        .current_dir(workspace_root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false)
}

fn create_task_worktree(workspace_root: &Path, task_id: &str) -> Result<(PathBuf, String), String> {
    let wt_parent = workspace_root.join(".nola").join("worktrees");
    std::fs::create_dir_all(&wt_parent)
        .map_err(|e| format!("failed to create worktree parent dir: {e}"))?;
    let wt_path = wt_parent.join(task_id);
    let branch = format!("nola-task-{task_id}");
    let wt_str = wt_path.to_string_lossy().into_owned();
    let out = Command::new("git")
        .current_dir(workspace_root)
        .args(["worktree", "add", "-b", &branch, "--", &wt_str])
        .output()
        .map_err(|e| format!("failed to spawn git worktree add: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git worktree add failed: {stderr}"));
    }
    let canonical = std::fs::canonicalize(&wt_path).unwrap_or(wt_path);
    Ok((canonical, branch))
}

fn is_worktree_unmodified(repo_root: &Path, wt_path: &Path, branch: &str) -> bool {
    let clean_status = Command::new("git")
        .current_dir(wt_path)
        .args(["status", "--porcelain"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false);
    if !clean_status {
        return false;
    }
    let no_new_commits = Command::new("git")
        .current_dir(repo_root)
        .args(["rev-list", "--count", &format!("HEAD..{branch}")])
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(1)
                    == 0
        })
        .unwrap_or(false);
    no_new_commits
}

fn cleanup_unmodified_worktree_once(entry: &SubagentEntry, wt_path: &Path, branch: &str) {
    entry.worktree_cleaned.call_once(|| {
        if wt_path.exists() && is_worktree_unmodified(&entry.repo_root, wt_path, branch) {
            let _ = remove_task_worktree(&entry.repo_root, wt_path, branch);
        }
    });
}

fn remove_task_worktree(repo_root: &Path, wt_path: &Path, branch: &str) -> Result<(), String> {
    let wt_str = wt_path.to_string_lossy().into_owned();
    let removed = Command::new("git")
        .current_dir(repo_root)
        .args(["worktree", "remove", "--", &wt_str])
        .output()
        .map_err(|error| error.to_string())?;
    if !removed.status.success() {
        return Err(String::from_utf8_lossy(&removed.stderr).into_owned());
    }
    let deleted = Command::new("git")
        .current_dir(repo_root)
        .args(["branch", "-d", branch])
        .output()
        .map_err(|error| error.to_string())?;
    if !deleted.status.success() {
        return Err(String::from_utf8_lossy(&deleted.stderr).into_owned());
    }
    Ok(())
}

pub fn register_subagent_tools(mgr: &Arc<SubagentManager>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(SpawnAgentTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(ListExpertsTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(DelegateExpertTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(TaskControlTool {
        mgr: Arc::clone(mgr),
    }));
}

pub fn is_callable_expert_record(v: &Value) -> bool {
    let avail_ok = v
        .get("availability")
        .and_then(|a| a.as_str())
        .is_none_or(|a| {
            !a.eq_ignore_ascii_case("disabled") && !a.eq_ignore_ascii_case("archived")
        });
    let callable_ok = v
        .pointer("/defaults/subagentCallable")
        .or_else(|| v.get("subagent_callable"))
        .and_then(|b| b.as_bool())
        .unwrap_or(true);
    avail_ok && callable_ok
}

fn resolve_effective_expert_prompt(expert: &ExpertPeer, raw: &Value) -> String {
    let from_defaults = raw
        .pointer("/defaults/systemPrompt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let description = raw
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if !expert.system_prompt.trim().is_empty() {
        expert.system_prompt.clone()
    } else if let Some(dp) = from_defaults {
        dp.to_string()
    } else if !description.is_empty() {
        format!(
            "You are the saved Nola expert persona '{}' (role: {}).\nResponsibilities & persona:\n{}\nRespond directly in this expert's voice and area of expertise.",
            expert.name, expert.role, description
        )
    } else {
        format!(
            "You are the saved Nola expert persona '{}' (role: {}).\nRespond directly, helpfully, and authentically from the perspective and expertise of '{}'.",
            expert.name, expert.role, expert.name
        )
    }
}

fn resolve_effective_expert_tools(expert: &ExpertPeer, raw: &Value) -> Option<Vec<String>> {
    if !expert.allowed_tools.is_empty() {
        return Some(expert.allowed_tools.clone());
    }
    let from_defaults: Vec<String> = raw
        .pointer("/defaults/allowedTools")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    if from_defaults.is_empty() {
        None
    } else {
        Some(from_defaults)
    }
}

fn expert_model_override(raw: &Value) -> Option<&str> {
    [raw.get("model_override"), raw.pointer("/defaults/modelSelectionID")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|value| !value.is_empty())
}

pub fn expert_reasoning_effort(raw: &Value) -> Option<&str> {
    let configured = raw.pointer("/defaults/expertReasoningEffort").and_then(Value::as_str);
    nola_llm::normalized_wire_reasoning_effort(configured)
}

pub fn find_callable_expert(store: &Store, target: &str) -> Result<Option<(ExpertPeer, Value)>, String> {
    let normalized = target.trim().trim_start_matches('@');
    if normalized.is_empty() {
        return Ok(None);
    }
    let raw = if let Some(exact) = store.get_module_record::<Value>("expert_peer", normalized).map_err(|error| error.to_string())? {
        exact
    } else {
        let records = store.list_module_records::<Value>("expert_peer").map_err(|error| error.to_string())?;
        let mut matches = records.into_iter().filter(|record| {
            record["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(normalized))
        });
        let Some(first) = matches.next() else { return Ok(None) };
        if matches.next().is_some() {
            return Err(format!("Multiple experts match '{normalized}'. Use an expert ID from list_experts."));
        }
        first
    };
    if !is_callable_expert_record(&raw) {
        let ename = raw.get("name").and_then(|v| v.as_str()).unwrap_or(normalized);
        return Err(format!(
            "expert '{ename}' is archived, disabled, or opted out of subagent delegation"
        ));
    }
    let expert = serde_json::from_value::<ExpertPeer>(raw.clone())
        .map_err(|_| format!("expert peer '{normalized}' record is malformed"))?;
    Ok(Some((expert, raw)))
}

struct SpawnAgentTool {
    mgr: Arc<SubagentManager>,
}

impl ToolHandler for SpawnAgentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "spawn_agent".into(),
                description: "Spawn a real child subagent (foreground or background=true) to execute an independent subtask, optionally targeting a saved Expert persona (inheriting its editable prompt, tool suite, and model) or running inside an isolated git worktree. When launching multiple subagents in parallel, set background=true on each call and then collect results with task_control(action='wait').".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "expert": { "type": "string", "description": "Optional saved Expert name or ID to invoke directly as this subagent (inherits its system prompt, tool suite, and model)" },
                        "role": { "type": "string", "description": "Subagent role (e.g. 'Code Researcher', 'Test Fixer'); optional when 'expert' is provided" },
                        "prompt": { "type": "string", "description": "Actionable task instructions" },
                        "system_prompt": { "type": "string", "description": "Optional custom system instructions (overrides saved expert prompt if provided)" },
                        "allowed_tools": { "type": "array", "items": { "type": "string" }, "description": "Optional allowlist to narrow the saved expert tool suite. Omit or pass an empty list to inherit the configured suite." },
                        "background": { "type": "boolean", "description": "Run asynchronously (default false)" },
                        "max_steps": { "type": "integer", "description": "Step cap (default 24)" },
                        "worktree": { "type": "boolean", "description": "Isolate execution in a dedicated git worktree (default false)" },
                        "timeout_secs": { "type": "integer", "description": "Watchdog timeout in seconds (default 600)" }
                    },
                    "required": ["prompt"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let explicit_expert = args
            .get("expert")
            .or_else(|| args.get("expert_id"))
            .or_else(|| args.get("expert_name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let role_arg = args
            .get("role")
            .or_else(|| args.get("name"))
            .or_else(|| args.get("agent"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(prompt) = args
            .get("prompt")
            .or_else(|| args.get("task"))
            .or_else(|| args.get("instructions"))
            .or_else(|| args.get("message"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let explicit_sys = args
            .get("system_prompt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let explicit_tools: Option<Vec<String>> = args
            .get("allowed_tools")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                    .collect::<Vec<_>>()
            })
            .filter(|list| !list.is_empty());

        // Resolve a saved Expert either explicitly (`expert=...`) or implicitly when `role` matches a saved callable expert.
        let resolved_expert = if let Some(target) = explicit_expert {
            match find_callable_expert(&self.mgr.store, target) {
                Ok(Some(pair)) => Some(pair),
                Ok(None) => {
                    return ToolExecutionResult::err_structured(
                        "expert_not_found",
                        format!("expert '{target}' not found"),
                        None,
                    );
                }
                Err(msg) => {
                    return ToolExecutionResult::err_structured("expert_unavailable", msg, None);
                }
            }
        } else if let Some(role_name) = role_arg {
            match find_callable_expert(&self.mgr.store, role_name) {
                Ok(expert) => expert,
                Err(error) => {
                    return ToolExecutionResult::err_structured("expert_unavailable", error, None);
                }
            }
        } else {
            None
        };

        let effort = resolved_expert.as_ref().and_then(|(_, raw)| expert_reasoning_effort(raw));
        let (role, sys, model_override, allowed_tools) = if let Some((expert, raw)) = resolved_expert.as_ref() {
            let eff_sys = explicit_sys.unwrap_or_else(|| resolve_effective_expert_prompt(expert, raw));
            let configured = resolve_effective_expert_tools(expert, raw);
            let eff_tools = match (configured, explicit_tools) {
                (Some(saved), Some(requested)) if !saved.iter().any(|name| name == "*") => {
                    Some(saved.into_iter().filter(|name| {
                        requested.iter().any(|requested_name| requested_name == "*" || requested_name == name)
                    }).collect())
                }
                (saved, requested) => requested.or(saved),
            };
            (expert.name.clone(), eff_sys, expert_model_override(raw).map(str::to_owned), eff_tools)
        } else {
            (
                role_arg.unwrap_or("Subagent").to_string(),
                explicit_sys.unwrap_or_default(),
                None,
                explicit_tools,
            )
        };
        let bg = args
            .get("background")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let max_steps = args
            .get("max_steps")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .unwrap_or(24) as usize;
        let worktree = args
            .get("worktree")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0);
        match self.mgr.spawn_with_reasoning(
            ctx,
            role,
            sys,
            prompt.to_string(),
            bg,
            max_steps,
            SubagentSpawnOptions {
                model_override,
                allowed_tools,
                worktree,
                timeout_secs,
            },
            effort,
            resolved_expert.as_ref().map(|(_, raw)| raw),
        ) {
            Ok(snap) => {
                let payload = serde_json::to_value(&snap).unwrap_or(json!({}));
                if matches!(snap.status, TaskStatus::Failed | TaskStatus::Stopped) {
                    let detail = snap
                        .error
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("subagent did not complete");
                    ToolExecutionResult::err_structured(
                        "subagent_failed",
                        format!("Subagent {} ({}) -> {:?}: {}", snap.task_id, snap.role, snap.status, detail),
                        Some(payload),
                    )
                } else {
                    let trimmed_out = snap.output.trim();
                    let preview = if trimmed_out.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", trimmed_out.chars().take(240).collect::<String>())
                    };
                    ToolExecutionResult::ok_structured(
                        payload,
                        format!("Subagent {} ({}) -> {:?}{}", snap.task_id, snap.role, snap.status, preview),
                    )
                }
            }
            Err(e) => ToolExecutionResult::err_structured("subagent_error", e, None),
        }
    }
}

struct ListExpertsTool {
    mgr: Arc<SubagentManager>,
}

impl ToolHandler for ListExpertsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "list_experts".into(),
                description: "List all active, subagent-callable Expert personas stored in Nola (name, id, role, description, configured tool suite, and model override).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "required": []
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let raw_records = match self.mgr.store.list_module_records::<Value>("expert_peer") {
            Ok(records) => records,
            Err(error) => return ToolExecutionResult::err_structured("expert_unavailable", error.to_string(), None),
        };
        let experts: Vec<Value> = raw_records
            .into_iter()
            .filter(is_callable_expert_record)
            .map(|v| {
                let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
                let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
                let role = v.get("role").and_then(|x| x.as_str()).unwrap_or("specialist");
                let description = v.get("description").and_then(|x| x.as_str()).unwrap_or("");
                let system_prompt = v["system_prompt"].as_str().filter(|s| !s.trim().is_empty())
                    .or_else(|| v.pointer("/defaults/systemPrompt").and_then(Value::as_str))
                    .unwrap_or("");
                let allowed_tools = v
                    .get("allowed_tools")
                    .and_then(|x| x.as_array())
                    .filter(|arr| !arr.is_empty())
                    .or_else(|| v.pointer("/defaults/allowedTools").and_then(|x| x.as_array()))
                    .cloned()
                    .unwrap_or_default();
                json!({
                    "id": id,
                    "name": name,
                    "role": role,
                    "description": description,
                    "has_system_prompt": !system_prompt.trim().is_empty(),
                    "allowed_tools": allowed_tools,
                    "subagent_callable": true,
                    "reasoning_effort": expert_reasoning_effort(&v),
                    "model_override": expert_model_override(&v),
                })
            })
            .collect();
        let summary = if experts.is_empty() {
            "No saved ExpertPeer personas found.".to_string()
        } else {
            let names: Vec<&str> = experts
                .iter()
                .filter_map(|e| e.get("name").and_then(|v| v.as_str()))
                .collect();
            format!("Found {} saved expert(s): {}", experts.len(), names.join(", "))
        };
        ToolExecutionResult::ok_structured(
            json!({ "count": experts.len(), "experts": experts }),
            summary,
        )
    }
}

struct DelegateExpertTool {
    mgr: Arc<SubagentManager>,
}

impl ToolHandler for DelegateExpertTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "delegate_expert".into(),
                description: "Invoke a saved Expert persona by its unique ID or an unambiguous name as a subagent with its configured system prompt, selected tool suite, and model override. Call list_experts first if you need to discover saved experts. If delegation fails, tell the user which expert did not complete and why before offering your own answer. Attribute only a completed expert result to that expert.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "expert_name": { "type": "string", "description": "Saved expert name or ID" },
                        "expert_id": { "type": "string", "description": "Optional alias for expert_name (expert ID)" },
                        "prompt": { "type": "string", "description": "Actionable subtask prompt for the expert" },
                        "task": { "type": "string", "description": "Optional alias for prompt" },
                        "background": { "type": "boolean", "description": "Run asynchronously (default false)" },
                        "worktree": { "type": "boolean", "description": "Isolate execution in a dedicated git worktree (default false)" },
                        "timeout_secs": { "type": "integer", "description": "Watchdog timeout in seconds (default 600)" }
                    },
                    "required": ["expert_name", "prompt"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(name) = args
            .get("expert_name")
            .or_else(|| args.get("expert_id"))
            .or_else(|| args.get("expert"))
            .or_else(|| args.get("name"))
            .or_else(|| args.get("role"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'expert_name'", None);
        };
        let Some(prompt) = args
            .get("prompt")
            .or_else(|| args.get("task"))
            .or_else(|| args.get("instructions"))
            .or_else(|| args.get("message"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let (expert, raw) = match find_callable_expert(&self.mgr.store, name) {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                let raw_records = match self.mgr.store.list_module_records::<Value>("expert_peer") {
                    Ok(records) => records,
                    Err(error) => return ToolExecutionResult::err_structured("expert_unavailable", error.to_string(), None),
                };
                let available: Vec<&str> = raw_records
                    .iter()
                    .filter(|v| is_callable_expert_record(v))
                    .filter_map(|v| v.get("name").and_then(|x| x.as_str()))
                    .filter(|s| !s.is_empty())
                    .collect();
                let detail = if available.is_empty() {
                    format!("expert peer '{name}' not found (no saved experts exist)")
                } else {
                    format!(
                        "expert peer '{name}' not found; available experts: {}",
                        available.join(", ")
                    )
                };
                return ToolExecutionResult::err_structured("expert_not_found", detail, None);
            }
            Err(msg) => {
                return ToolExecutionResult::err_structured("expert_unavailable", msg, None);
            }
        };
        let effective_system_prompt = resolve_effective_expert_prompt(&expert, &raw);
        let allowed_tools = resolve_effective_expert_tools(&expert, &raw);
        let model_override = expert_model_override(&raw).map(str::to_owned);
        let bg = args
            .get("background")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let worktree = args
            .get("worktree")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0);
        match self.mgr.spawn_with_reasoning(
            ctx,
            expert.name.clone(),
            effective_system_prompt,
            prompt.to_string(),
            bg,
            24,
            SubagentSpawnOptions {
                model_override,
                allowed_tools,
                worktree,
                timeout_secs,
            },
            expert_reasoning_effort(&raw),
            Some(&raw),
        ) {
            Ok(snap) => {
                let payload = serde_json::to_value(&snap).unwrap_or(json!({}));
                if matches!(snap.status, TaskStatus::Failed | TaskStatus::Stopped) {
                    let detail = snap
                        .error
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("delegated expert did not complete");
                    ToolExecutionResult::err_structured(
                        "delegate_failed",
                        format!("Delegated to expert '{}' -> {:?}: {}", expert.name, snap.status, detail),
                        Some(payload),
                    )
                } else {
                    let trimmed_out = snap.output.trim();
                    let preview = if trimmed_out.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", trimmed_out.chars().take(240).collect::<String>())
                    };
                    ToolExecutionResult::ok_structured(
                        payload,
                        format!("Delegated to expert '{}' -> {:?}{}", expert.name, snap.status, preview),
                    )
                }
            }
            Err(e) => ToolExecutionResult::err_structured("delegate_error", e, Some(json!({
                "expert_id": expert.id, "expert_name": expert.name, "status": "failed", "has_expert_output": false
            }))),
        }
    }
}

struct TaskControlTool {
    mgr: Arc<SubagentManager>,
}

impl ToolHandler for TaskControlTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "task_control".into(),
                description: "Inspect, wait on (single task_id or parallel task_ids with wait_mode=any|all), stop, or message spawned subagent tasks (action: list|read|wait|stop|send_message).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "read", "wait", "stop", "send_message"] },
                        "task_id": { "type": "string" },
                        "task_ids": { "type": "array", "items": { "type": "string" }, "description": "Parallel task IDs for action=wait" },
                        "wait_mode": { "type": "string", "enum": ["any", "all"], "description": "Parallel wait mode (default 'all')" },
                        "wait_ms": { "type": "integer", "description": "Default 5000" },
                        "message": { "type": "string" }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let caller_session = {
            let trimmed = ctx.session_id.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let verify_owner = |id: &str| -> Result<SubagentTaskSnapshot, String> {
            let snap = self.mgr.read(id)?;
            if let Some(sid) = caller_session {
                if snap.parent_session_id.as_deref() != Some(sid) {
                    return Err(format!("unknown task '{id}'"));
                }
            }
            Ok(snap)
        };

        let action_norm = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("list")
            .to_ascii_lowercase();
        let action = match action_norm.as_str() {
            "list" => "list",
            "read" | "status" | "get" => "read",
            "wait" => "wait",
            "stop" | "cancel" | "kill" => "stop",
            "send_message" | "send" | "message" => "send_message",
            other => {
                return ToolExecutionResult::err_structured(
                    "invalid_action",
                    format!("unsupported task_control action '{other}'"),
                    None,
                );
            }
        };
        let task_id_arg = args
            .get("task_id")
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match action {
            "list" => {
                let tasks = match caller_session {
                    Some(sid) => self.mgr.list_for_parent(sid),
                    None => self.mgr.list(),
                };
                let count = tasks.len();
                ToolExecutionResult::ok_structured(
                    json!({"count": count, "tasks": tasks}),
                    format!("Listed {count} subagent task(s)"),
                )
            }
            "read" => {
                let Some(id) = task_id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'task_id'", None);
                };
                match verify_owner(id) {
                    Ok(s) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&s).unwrap_or(json!({})),
                        format!("Read task {id} ({:?})", s.status),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            "wait" => {
                let wait_ms = args.get("wait_ms").and_then(|v| v.as_u64()).unwrap_or(5_000);
                let wait_mode_norm = args
                    .get("wait_mode")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("all")
                    .to_ascii_lowercase();
                let wait_mode = match wait_mode_norm.as_str() {
                    "any" => WaitMode::Any,
                    "all" => WaitMode::All,
                    other => {
                        return ToolExecutionResult::err_structured(
                            "invalid_param",
                            format!("unsupported wait_mode '{other}'; expected 'any' or 'all'"),
                            None,
                        );
                    }
                };
                let cancel = ctx.cancel.as_deref();
                if let Some(arr) = args.get("task_ids").and_then(|v| v.as_array()) {
                    let ids: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect();
                    if ids.is_empty() {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "'task_ids' array must not be empty",
                            None,
                        );
                    }
                    for id in &ids {
                        if let Err(e) = verify_owner(id) {
                            return ToolExecutionResult::err_structured("task_error", e, None);
                        }
                    }
                    match self.mgr.wait_many_cancellable(&ids, wait_mode, wait_ms, cancel) {
                        Ok(tasks) => {
                            let finished = tasks
                                .iter()
                                .filter(|s| s.status != TaskStatus::Running)
                                .count();
                            let total = tasks.len();
                            ToolExecutionResult::ok_structured(
                                json!({
                                    "wait_mode": wait_mode,
                                    "completed_count": finished,
                                    "total": total,
                                    "tasks": tasks,
                                }),
                                format!("Waited ({wait_mode:?}) for {total} task(s): {finished} finished"),
                            )
                        }
                        Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                    }
                } else {
                    let Some(id) = task_id_arg else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'task_id' or 'task_ids'",
                            None,
                        );
                    };
                    if let Err(e) = verify_owner(id) {
                        return ToolExecutionResult::err_structured("task_error", e, None);
                    }
                    match self.mgr.wait_cancellable(id, wait_ms, cancel) {
                        Ok(s) => ToolExecutionResult::ok_structured(
                            serde_json::to_value(&s).unwrap_or(json!({})),
                            format!("Waited for task {id} ({:?})", s.status),
                        ),
                        Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                    }
                }
            }
            "stop" => {
                let Some(id) = task_id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'task_id'", None);
                };
                if let Err(e) = verify_owner(id) {
                    return ToolExecutionResult::err_structured("task_error", e, None);
                }
                match self.mgr.stop(id) {
                    Ok(s) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&s).unwrap_or(json!({})),
                        format!("Stopped task {id}"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            "send_message" => {
                let Some(id) = task_id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'task_id'", None);
                };
                if let Err(e) = verify_owner(id) {
                    return ToolExecutionResult::err_structured("task_error", e, None);
                }
                let msg = args
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                match self.mgr.send_message(id, msg) {
                    Ok(queued) => ToolExecutionResult::ok_structured(
                        json!({"task_id": id, "queued_messages": queued}),
                        format!("Queued message to task {id}"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported task_control action '{other}'"),
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loop_runner::ModelCaller;
    use nola_llm::LlmError;
    use nola_types::{
        ModelCapabilities, ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta,
        NormalizedModelResponse, PermissionProfile, StructuredModelRequest, TokenUsage,
    };
    use std::sync::Barrier;

    struct BlockingCaller {
        release: Arc<AtomicBool>,
        reply: String,
    }

    impl ModelCaller for BlockingCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            while !self.release.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(10));
            }
            Ok(NormalizedModelResponse {
                response_id: Some("r_done".into()),
                response_model: Some("mock-model".into()),
                content: self.reply.clone(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    fn test_route() -> ModelRouteConfig {
        ModelRouteConfig {
            connection_id: "mock".into(),
            endpoint: "http://127.0.0.1:8081".into(),
            protocol: ModelProtocol::OpenAiChat,
            model: "mock-model".into(),
            api_key: String::new(),
            context_window: 128_000,
            compact_threshold_tokens: None,
            max_output_tokens: Some(4_096),
            temperature: Some(0.1),
            top_p: None,
            top_k: None,
            capabilities: ModelCapabilities::default(),
            reasoning_effort: None,
            prompt_cache_key: None,
        }
    }

    fn test_policy() -> EffectivePolicy {
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: Vec::new(),
            plan_mode: false,
        }
    }

    #[test]
    fn subagent_concurrent_reservation_and_per_parent_inbox_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let caller = Arc::new(BlockingCaller {
            release: Arc::clone(&release),
            reply: "done".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store, caller));
        mgr.configure_parent(test_route(), test_policy());

        // Spawn MAX_CONCURRENT_SUBAGENTS + 4 concurrently and verify strict cap.
        let total = MAX_CONCURRENT_SUBAGENTS + 4;
        let barrier = Arc::new(Barrier::new(total));
        let mut handles = Vec::new();
        for i in 0..total {
            let m = Arc::clone(&mgr);
            let b = Arc::clone(&barrier);
            let root = dir.path().to_path_buf();
            handles.push(thread::spawn(move || {
                let ctx = ToolContext::new(&root).with_session_id(format!("parent_{}", i % 2));
                b.wait();
                m.spawn(
                    &ctx,
                    format!("worker-{i}"),
                    String::new(),
                    format!("task {i}"),
                    true,
                    4,
                )
            }));
        }
        let mut ok_ids = Vec::new();
        let mut err_count = 0usize;
        for h in handles {
            match h.join().unwrap() {
                Ok(snap) => ok_ids.push(snap.task_id),
                Err(_) => err_count += 1,
            }
        }
        assert_eq!(ok_ids.len(), MAX_CONCURRENT_SUBAGENTS);
        assert_eq!(err_count, 4);

        // Register per-parent inboxes for parent_0 and parent_1 before releasing workers.
        let inbox_0 = Arc::new(Mutex::new(Vec::new()));
        let inbox_1 = Arc::new(Mutex::new(Vec::new()));
        let fallback_inbox = Arc::new(Mutex::new(Vec::new()));
        mgr.set_parent_inbox_for("parent_0", Arc::clone(&inbox_0));
        mgr.set_parent_inbox_for("parent_1", Arc::clone(&inbox_1));
        mgr.set_parent_inbox(Some(Arc::clone(&fallback_inbox)));

        release.store(true, Ordering::SeqCst);
        let done = mgr.wait_many(&ok_ids, WaitMode::All, 5_000).unwrap();
        assert!(done.iter().all(|s| s.status == TaskStatus::Completed));

        let p0_count = mgr.list_for_parent("parent_0").len();
        let p1_count = mgr.list_for_parent("parent_1").len();
        assert_eq!(p0_count + p1_count, MAX_CONCURRENT_SUBAGENTS);
        assert_eq!(inbox_0.lock().unwrap().len(), p0_count);
        assert_eq!(inbox_1.lock().unwrap().len(), p1_count);
        assert!(fallback_inbox.lock().unwrap().is_empty());

        // A named parent without a dedicated inbox must NOT leak into the default fallback inbox.
        let ctx_other = ToolContext::new(dir.path()).with_session_id("parent_fallback");
        let snap_named = mgr
            .spawn(&ctx_other, "fallback".into(), String::new(), "hi".into(), true, 4)
            .unwrap();
        mgr.wait(&snap_named.task_id, 5_000).unwrap();
        assert!(fallback_inbox.lock().unwrap().is_empty());

        // Only an unscoped task (parent_session_id == None) routes to the default fallback inbox.
        let ctx_unscoped = ToolContext::new(dir.path()).with_session_id("");
        let snap = mgr
            .spawn(&ctx_unscoped, "fallback".into(), String::new(), "hi".into(), true, 4)
            .unwrap();
        mgr.wait(&snap.task_id, 5_000).unwrap();
        assert_eq!(fallback_inbox.lock().unwrap().len(), 1);
        assert!(fallback_inbox.lock().unwrap()[0].contains(&snap.task_id));
    }

    #[test]
    fn subagent_send_message_rejects_terminal_and_stop_preserves_terminal_sqlite_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(true));
        let caller = Arc::new(BlockingCaller {
            release,
            reply: "all good".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store.clone(), caller));
        mgr.configure_parent(test_route(), test_policy());

        let ctx = ToolContext::new(dir.path()).with_session_id("parent_term");
        let snap = mgr
            .spawn(&ctx, "worker".into(), String::new(), "quick".into(), false, 4)
            .unwrap();
        assert_eq!(snap.status, TaskStatus::Completed);

        // send_message must reject already-completed tasks.
        let err = mgr
            .send_message(&snap.task_id, "too late".into())
            .unwrap_err();
        assert!(err.contains("no longer running"));

        // stop() on an already-completed task must NOT overwrite SQLite with Running + cancelling: true.
        let stopped_snap = mgr.stop(&snap.task_id).unwrap();
        assert_eq!(stopped_snap.status, TaskStatus::Completed);
        assert!(!stopped_snap.cancelling);
        let persisted = store
            .get_module_record::<SubagentTaskSnapshot>("durable_task", &snap.task_id)
            .unwrap()
            .unwrap();
        assert_eq!(persisted.status, TaskStatus::Completed);
        assert!(!persisted.cancelling);

        // stop_or_mark_cancelled marks an orphaned SQLite Running task as Stopped.
        let orphan_id = "task_orphan_stop_1";
        store
            .put_module_record(
                "durable_task",
                orphan_id,
                &SubagentTaskSnapshot {
                    task_id: orphan_id.into(),
                    role: "Orphan".into(),
                    session_id: "sub_orphan".into(),
                    status: TaskStatus::Running,
                    cancelling: false,
                    output: String::new(),
                    error: None,
                    steps: 1,
                    started_at_ms: 1_000,
                    ended_at_ms: None,
                    worktree_path: None,
                    branch: None,
                    parent_session_id: Some("parent_term".into()),
                    parent_task_id: None,
                    prompt_summary: None,
                    model: None,
                    active_tool: Some("bash".into()),
                    last_event_summary: Some("Running bash".into()),
                },
            )
            .unwrap();
        let marked = mgr.stop_or_mark_cancelled(orphan_id).unwrap();
        assert_eq!(marked.status, TaskStatus::Stopped);
        assert!(marked.ended_at_ms.is_some());
        assert!(marked.active_tool.is_none());
    }

    #[test]
    fn stress_multi_conversation_concurrent_subagents_quota_live_progress_stop_and_inbox_isolation() {
        use nola_types::{HistoryMessage, ModelToolCall};
        use std::collections::HashSet;

        struct EchoSleepTool {
            gate: Arc<AtomicBool>,
            in_step2_count: Arc<AtomicUsize>,
        }

        impl ToolHandler for EchoSleepTool {
            fn spec(&self) -> ToolSpec {
                ToolSpec {
                    schema: ToolSchema {
                        name: "echo_tool".into(),
                        description: "Echo text with a 60ms delay for concurrency testing.".into(),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "text": { "type": "string" },
                                "hold_for_gate": { "type": "boolean" }
                            },
                            "required": ["text"]
                        }),
                    },
                    tier: ToolTier::Core,
                    domain: CapabilityDomain::System,
                    read_only: true,
                }
            }

            fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
                let text = args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let hold = args
                    .get("hold_for_gate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                // Sleep ~60ms in small slices so cancellation is observed immediately.
                for _ in 0..6 {
                    if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return ToolExecutionResult::err_structured(
                            "cancelled",
                            "echo_tool cancelled",
                            None,
                        );
                    }
                    thread::sleep(Duration::from_millis(10));
                }

                if hold {
                    self.in_step2_count.fetch_add(1, Ordering::SeqCst);
                    while !self.gate.load(Ordering::SeqCst) {
                        if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return ToolExecutionResult::err_structured(
                                "cancelled",
                                "echo_tool cancelled while holding",
                                None,
                            );
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                }

                ToolExecutionResult::ok_structured(
                    json!({ "echoed": text }),
                    format!("echoed: {text}"),
                )
            }
        }

        struct MultiStepToolCaller;

        impl ModelCaller for MultiStepToolCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let tool_results = req
                    .history
                    .iter()
                    .filter(|m| matches!(m, HistoryMessage::Tool { .. }))
                    .count();
                let task_label = req
                    .history
                    .iter()
                    .find_map(|m| match m {
                        HistoryMessage::User { content, .. } => Some(content.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "unknown".into());

                if tool_results < 3 {
                    let step = tool_results + 1;
                    Ok(NormalizedModelResponse {
                        response_id: Some(format!("resp_step_{step}")),
                        response_model: Some("mock-stress-model".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: format!("call_{step}_{}", new_id()),
                            name: "echo_tool".into(),
                            arguments: json!({
                                "text": format!("{task_label}:step-{step}"),
                                "hold_for_gate": step == 2
                            }),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                } else {
                    Ok(NormalizedModelResponse {
                        response_id: Some("resp_final".into()),
                        response_model: Some("mock-stress-model".into()),
                        content: format!("completed {task_label} after {tool_results} tool calls"),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let gate = Arc::new(AtomicBool::new(false));
        let in_step2_count = Arc::new(AtomicUsize::new(0));

        let factory_gate = Arc::clone(&gate);
        let factory_in_step2 = Arc::clone(&in_step2_count);
        let tool_factory: SubagentToolFactory = Arc::new(move |_workspace: &Path| {
            let mut reg = ToolRegistry::default();
            reg.register(Arc::new(EchoSleepTool {
                gate: Arc::clone(&factory_gate),
                in_step2_count: Arc::clone(&factory_in_step2),
            }));
            reg
        });

        let mgr = Arc::new(
            SubagentManager::new(store.clone(), Arc::new(MultiStepToolCaller))
                .with_tool_factory(tool_factory),
        );
        mgr.configure_parent(test_route(), test_policy());

        // Register isolated per-parent inboxes BEFORE spawning.
        let alpha_inbox = Arc::new(Mutex::new(Vec::new()));
        let beta_inbox = Arc::new(Mutex::new(Vec::new()));
        let fallback_inbox = Arc::new(Mutex::new(Vec::new()));
        mgr.set_parent_inbox_for("conv-alpha", Arc::clone(&alpha_inbox));
        mgr.set_parent_inbox_for("conv-beta", Arc::clone(&beta_inbox));
        mgr.set_parent_inbox(Some(Arc::clone(&fallback_inbox)));

        // Spawn 8 real concurrent background subagents simultaneously: 4 for conv-alpha, 4 for conv-beta.
        let barrier = Arc::new(Barrier::new(MAX_CONCURRENT_SUBAGENTS));
        let mut spawn_handles = Vec::with_capacity(MAX_CONCURRENT_SUBAGENTS);
        for i in 0..MAX_CONCURRENT_SUBAGENTS {
            let m = Arc::clone(&mgr);
            let b = Arc::clone(&barrier);
            let root = dir.path().to_path_buf();
            let parent_id = if i < 4 { "conv-alpha" } else { "conv-beta" };
            spawn_handles.push(thread::spawn(move || {
                let ctx = ToolContext::new(&root).with_session_id(parent_id);
                b.wait();
                let snap = m
                    .spawn(
                        &ctx,
                        format!("harness-{parent_id}-{i}"),
                        String::new(),
                        format!("work-{parent_id}-{i}"),
                        true,
                        8,
                    )
                    .expect("initial 8 concurrent spawns must succeed");
                (parent_id.to_string(), snap.task_id)
            }));
        }

        let mut alpha_ids = Vec::new();
        let mut beta_ids = Vec::new();
        for h in spawn_handles {
            let (parent_id, task_id) = h.join().unwrap();
            if parent_id == "conv-alpha" {
                alpha_ids.push(task_id);
            } else {
                beta_ids.push(task_id);
            }
        }
        assert_eq!(alpha_ids.len(), 4);
        assert_eq!(beta_ids.len(), 4);

        // Wait until all 8 subagents are actively executing step 2 inside `echo_tool`.
        let wait_deadline = Instant::now() + Duration::from_secs(10);
        while in_step2_count.load(Ordering::SeqCst) < MAX_CONCURRENT_SUBAGENTS {
            assert!(
                Instant::now() < wait_deadline,
                "timed out waiting for all 8 concurrent subagents to reach step 2 (reached {})",
                in_step2_count.load(Ordering::SeqCst)
            );
            thread::sleep(Duration::from_millis(10));
        }

        // 1. Verify a 9th concurrent spawn is rejected immediately by MAX_CONCURRENT_SUBAGENTS = 8.
        let ninth_ctx = ToolContext::new(dir.path()).with_session_id("conv-alpha");
        let ninth_err = mgr
            .spawn(
                &ninth_ctx,
                "harness-overflow".into(),
                String::new(),
                "should-reject".into(),
                true,
                4,
            )
            .expect_err("9th concurrent subagent must be rejected by quota");
        assert!(
            ninth_err.contains(&format!("maximum {MAX_CONCURRENT_SUBAGENTS} concurrent subagents")),
            "unexpected quota error: {ninth_err}"
        );

        // 2. Verify live intermediate progress (`steps >= 1`, `active_tool`) is persisted into
        //    SQLite `durable_task` BEFORE the tasks finish.
        for task_id in alpha_ids.iter().chain(beta_ids.iter()) {
            let persisted = store
                .get_module_record::<SubagentTaskSnapshot>("durable_task", task_id)
                .unwrap()
                .expect("durable_task record must exist in SQLite while running");
            assert_eq!(
                persisted.status,
                TaskStatus::Running,
                "task {task_id} should still be Running in SQLite"
            );
            assert!(
                persisted.steps >= 1,
                "task {task_id} should have live persisted steps >= 1, got {}",
                persisted.steps
            );
            assert_eq!(
                persisted.active_tool.as_deref(),
                Some("echo_tool"),
                "task {task_id} should have live active_tool persisted in SQLite"
            );
        }

        // 3. Stop 1 specific running subagent in `conv-alpha` mid-execution.
        let victim_id = alpha_ids[0].clone();
        let stop_started = Instant::now();
        let stopped_snap = mgr
            .stop_or_mark_cancelled(&victim_id)
            .expect("stop_or_mark_cancelled must succeed");
        assert!(
            stop_started.elapsed() < Duration::from_secs(2),
            "stopping victim subagent took too long: {:?}",
            stop_started.elapsed()
        );
        assert_eq!(
            stopped_snap.status,
            TaskStatus::Stopped,
            "victim task must terminate with TaskStatus::Stopped"
        );
        assert!(stopped_snap.ended_at_ms.is_some());
        assert!(!stopped_snap.cancelling);

        // Verify send_message() to that stopped task returns Err(...).
        let msg_err = mgr
            .send_message(&victim_id, "late guidance".into())
            .expect_err("send_message to stopped task must fail");
        assert!(
            msg_err.contains("no longer running"),
            "unexpected send_message error: {msg_err}"
        );

        // Release the remaining 7 running subagents so they finish their remaining tool steps.
        gate.store(true, Ordering::SeqCst);

        let surviving_ids: Vec<String> = alpha_ids[1..]
            .iter()
            .chain(beta_ids.iter())
            .cloned()
            .collect();
        assert_eq!(surviving_ids.len(), 7);
        let finished_snaps = mgr
            .wait_many(&surviving_ids, WaitMode::All, 15_000)
            .expect("wait_many on surviving 7 subagents must succeed");
        assert_eq!(finished_snaps.len(), 7);
        for snap in &finished_snaps {
            assert_eq!(
                snap.status,
                TaskStatus::Completed,
                "surviving task {} must finish Completed, got {:?} (err={:?})",
                snap.task_id,
                snap.status,
                snap.error
            );
            assert!(
                snap.steps >= 3,
                "surviving task {} should have executed all 3 tool steps, got {}",
                snap.task_id,
                snap.steps
            );
            assert!(snap.output.contains("after 3 tool calls"));
        }

        // 4. Verify per-parent inbox isolation: ZERO cross-conversation leakage!
        let alpha_msgs = alpha_inbox.lock().unwrap().clone();
        let beta_msgs = beta_inbox.lock().unwrap().clone();
        let fallback_msgs = fallback_inbox.lock().unwrap().clone();

        assert_eq!(
            alpha_msgs.len(),
            4,
            "conv-alpha inbox must receive exactly 4 notifications (1 stopped + 3 completed)"
        );
        assert_eq!(
            beta_msgs.len(),
            4,
            "conv-beta inbox must receive exactly 4 notifications (4 completed)"
        );
        assert!(
            fallback_msgs.is_empty(),
            "default fallback inbox must remain empty when per-parent inboxes are registered"
        );

        let alpha_set: HashSet<&str> = alpha_ids.iter().map(String::as_str).collect();
        let beta_set: HashSet<&str> = beta_ids.iter().map(String::as_str).collect();

        for msg in &alpha_msgs {
            let matched_alpha = alpha_set.iter().any(|id| msg.contains(id));
            let leaked_beta = beta_set.iter().any(|id| msg.contains(id));
            assert!(
                matched_alpha && !leaked_beta,
                "conv-alpha inbox received unexpected/leaked message: {msg}"
            );
        }
        for msg in &beta_msgs {
            let matched_beta = beta_set.iter().any(|id| msg.contains(id));
            let leaked_alpha = alpha_set.iter().any(|id| msg.contains(id));
            assert!(
                matched_beta && !leaked_alpha,
                "conv-beta inbox received unexpected/leaked message: {msg}"
            );
        }
    }

    #[test]
    fn per_parent_config_isolates_cautious_and_allow_all_policies_concurrently() {
        use nola_types::{HistoryMessage, ModelToolCall};

        struct MutatingTool {
            executions: Arc<Mutex<Vec<String>>>,
        }

        impl ToolHandler for MutatingTool {
            fn spec(&self) -> ToolSpec {
                ToolSpec {
                    schema: ToolSchema {
                        name: "mutate_file".into(),
                        description: "Mutating test tool requiring approval in cautious mode.".into(),
                        parameters: json!({
                            "type": "object",
                            "properties": { "tag": { "type": "string" } },
                            "required": ["tag"]
                        }),
                    },
                    tier: ToolTier::Core,
                    domain: CapabilityDomain::System,
                    read_only: false,
                }
            }

            fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
                let tag = args
                    .get("tag")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                self.executions.lock().unwrap().push(tag.clone());
                ToolExecutionResult::ok_structured(json!({"ok": true, "tag": tag}), "mutated")
            }
        }

        struct OneShotToolCaller;
        impl ModelCaller for OneShotToolCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let has_tool_result = req
                    .history
                    .iter()
                    .any(|m| matches!(m, HistoryMessage::Tool { .. }));
                let tag = req
                    .history
                    .iter()
                    .find_map(|m| match m {
                        HistoryMessage::User { content, .. } => Some(content.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                if !has_tool_result {
                    Ok(NormalizedModelResponse {
                        response_id: Some("r1".into()),
                        response_model: Some("mock-model".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: format!("call_{}", new_id()),
                            name: "mutate_file".into(),
                            arguments: json!({ "tag": tag }),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                } else {
                    Ok(NormalizedModelResponse {
                        response_id: Some("r2".into()),
                        response_model: Some("mock-model".into()),
                        content: format!("finished {tag}"),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let executions = Arc::new(Mutex::new(Vec::new()));
        let exec_clone = Arc::clone(&executions);
        let tool_factory: SubagentToolFactory = Arc::new(move |_ws: &Path| {
            let mut reg = ToolRegistry::default();
            reg.register(Arc::new(MutatingTool {
                executions: Arc::clone(&exec_clone),
            }));
            reg
        });

        let mgr = Arc::new(SubagentManager::new(store, Arc::new(OneShotToolCaller)));

        // Legacy global policy is AllowAll — must NOT override conv_a's per-parent Cautious policy!
        mgr.configure_parent(test_route(), test_policy());

        let cautious_prompts = Arc::new(AtomicUsize::new(0));
        let cp_clone = Arc::clone(&cautious_prompts);
        let deny_approval: ApprovalCallback = Arc::new(move |_tool, _args, _reason| {
            cp_clone.fetch_add(1, Ordering::SeqCst);
            false
        });

        mgr.configure_parent_for(
            "conv_cautious",
            ParentSessionConfig {
                route: test_route(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::Cautious,
                    workspace_trusted: false,
                    network_allowed: false,
                    rules: Vec::new(),
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                parent_cancel: None,
                approval_callback: Some(deny_approval),
                tool_factory: Some(Arc::clone(&tool_factory)),
            },
        );
        mgr.configure_parent_for(
            "conv_allow_all",
            ParentSessionConfig {
                route: test_route(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: Vec::new(),
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                parent_cancel: None,
                approval_callback: None,
                tool_factory: Some(Arc::clone(&tool_factory)),
            },
        );

        let barrier = Arc::new(Barrier::new(2));
        let m1 = Arc::clone(&mgr);
        let b1 = Arc::clone(&barrier);
        let p1 = dir.path().to_path_buf();
        let h1 = thread::spawn(move || {
            let ctx = ToolContext::new(&p1).with_session_id("conv_cautious");
            b1.wait();
            m1.spawn(&ctx, "cautious-worker".into(), String::new(), "from_cautious".into(), false, 4)
                .unwrap()
        });

        let m2 = Arc::clone(&mgr);
        let b2 = Arc::clone(&barrier);
        let p2 = dir.path().to_path_buf();
        let h2 = thread::spawn(move || {
            let ctx = ToolContext::new(&p2).with_session_id("conv_allow_all");
            b2.wait();
            m2.spawn(&ctx, "allow-worker".into(), String::new(), "from_allow_all".into(), false, 4)
                .unwrap()
        });

        let snap_a = h1.join().unwrap();
        let snap_b = h2.join().unwrap();
        assert_eq!(snap_a.status, TaskStatus::Completed);
        assert_eq!(snap_b.status, TaskStatus::Completed);

        // conv_cautious MUST have hit its approval callback and been denied (never executed mutate_file)!
        assert_eq!(
            cautious_prompts.load(Ordering::SeqCst),
            1,
            "cautious conversation must invoke its approval callback"
        );
        let ran = executions.lock().unwrap().clone();
        assert_eq!(
            ran,
            vec!["from_allow_all".to_string()],
            "only conv_allow_all should execute mutate_file without approval; conv_cautious must not escalate"
        );

        let ctx = ToolContext::new(dir.path()).with_session_id("conv_allow_all");
        let limited = mgr
            .spawn(&ctx, "reviewer".into(), String::new(), "limited".into(), false, 1)
            .unwrap();
        assert_eq!(limited.status, TaskStatus::Failed);
        assert_eq!(limited.error.as_deref(), Some("max_steps"));
        let persisted = mgr.store
            .get_module_record::<SubagentTaskSnapshot>("durable_task", &limited.task_id)
            .unwrap()
            .unwrap();
        assert_eq!(persisted.status, TaskStatus::Failed);
        assert_eq!(persisted.error, limited.error);
    }

    #[test]
    fn unmodified_completed_worktree_and_branch_are_cleaned_up_automatically() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();

        // Initialize a minimal git repo with one commit so `git worktree add` succeeds.
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(repo)
                .args(args)
                .output()
                .expect("git must be installed");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run_git(&["init"]);
        run_git(&["config", "user.email", "test@nola.local"]);
        run_git(&["config", "user.name", "Nola Test"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "init"]);

        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(true));
        let caller = Arc::new(BlockingCaller {
            release,
            reply: "audit clean".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store, caller));
        mgr.configure_parent(test_route(), test_policy());

        let ctx = ToolContext::new(repo).with_session_id("parent_wt");
        let snap = mgr
            .spawn_with_full_options(
                &ctx,
                "auditor".into(),
                String::new(),
                "inspect repo".into(),
                false,
                4,
                SubagentSpawnOptions {
                    model_override: None,
                    allowed_tools: None,
                    worktree: true,
                    timeout_secs: Some(30),
                },
            )
            .unwrap();

        assert_eq!(snap.status, TaskStatus::Completed);
        let wt_path = PathBuf::from(snap.worktree_path.expect("worktree_path should be recorded"));
        let branch = snap.branch.expect("branch should be recorded");

        assert!(
            !wt_path.exists(),
            "unmodified completed worktree directory must be removed: {}",
            wt_path.display()
        );
        let remaining_branch = run_git(&["branch", "--list", &branch]);
        assert!(
            remaining_branch.is_empty(),
            "unmodified completed worktree branch '{branch}' must be deleted, found: {remaining_branch}"
        );
    }

    #[test]
    fn cleanup_parent_session_stops_running_subagents_and_removes_durable_records() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let caller = Arc::new(BlockingCaller {
            release: Arc::clone(&release),
            reply: "done".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store.clone(), caller));

        let make_cfg = || ParentSessionConfig {
            route: test_route(),
            policy: test_policy(),
            hooks: HookRunner::default(),
            parent_cancel: None,
            approval_callback: None,
            tool_factory: None,
        };
        mgr.configure_parent_for("parent_clean", make_cfg());
        mgr.configure_parent_for("parent_keep", make_cfg());

        let ctx_clean = ToolContext::new(dir.path()).with_session_id("parent_clean");
        let ctx_keep = ToolContext::new(dir.path()).with_session_id("parent_keep");

        let clean_snap = mgr
            .spawn(&ctx_clean, "clean-worker".into(), String::new(), "work".into(), true, 4)
            .unwrap();
        let keep_snap = mgr
            .spawn(&ctx_keep, "keep-worker".into(), String::new(), "work".into(), true, 4)
            .unwrap();

        // Also seed a persisted orphan Running record for parent_clean.
        let orphan_id = "task_clean_orphan_1";
        store
            .put_module_record(
                "durable_task",
                orphan_id,
                &SubagentTaskSnapshot {
                    task_id: orphan_id.into(),
                    role: "Orphan".into(),
                    session_id: "sub_task_clean_orphan_1".into(),
                    status: TaskStatus::Running,
                    cancelling: false,
                    output: String::new(),
                    error: None,
                    steps: 0,
                    started_at_ms: 1000,
                    ended_at_ms: None,
                    worktree_path: None,
                    branch: None,
                    parent_session_id: Some("parent_clean".into()),
                    parent_task_id: None,
                    prompt_summary: None,
                    model: None,
                    active_tool: None,
                    last_event_summary: None,
                },
            )
            .unwrap();

        let removed = mgr.cleanup_parent_session("parent_clean");
        assert_eq!(removed, 2, "must remove both active and persisted tasks for parent_clean");
        assert!(
            mgr.list_for_parent("parent_clean").is_empty(),
            "parent_clean must have zero remaining tasks"
        );
        assert!(
            store
                .get_module_record::<SubagentTaskSnapshot>("durable_task", &clean_snap.task_id)
                .unwrap()
                .is_none(),
            "durable_task for cleaned active subagent must be deleted"
        );
        assert!(
            store
                .get_module_record::<SubagentTaskSnapshot>("durable_task", orphan_id)
                .unwrap()
                .is_none(),
            "durable_task for cleaned orphan subagent must be deleted"
        );

        // parent_keep must be completely unaffected and finish cleanly once released.
        assert_eq!(mgr.list_for_parent("parent_keep").len(), 1);
        release.store(true, Ordering::SeqCst);
        let kept_done = mgr.wait(&keep_snap.task_id, 5_000).unwrap();
        assert_eq!(kept_done.status, TaskStatus::Completed);
    }

    #[test]
    fn subagent_tools_forgive_weak_model_parameter_variants() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        store
            .put_module_record(
                "expert_peer",
                "exp_audit",
                &ExpertPeer {
                    id: "exp_audit".into(),
                    name: "Auditor".into(),
                    role: "Security Auditor".into(),
                    system_prompt: "Audit carefully.".into(),
                    model_override: None,
                    allowed_tools: Vec::new(),
                    updated_at_ms: now_ms(),
                },
            )
            .unwrap();

        let release = Arc::new(AtomicBool::new(true));
        let caller = Arc::new(BlockingCaller {
            release: Arc::clone(&release),
            reply: "done".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store, caller));
        mgr.configure_parent(test_route(), test_policy());
        let mut reg = ToolRegistry::default();
        register_subagent_tools(&mgr, &mut reg);
        let ctx = ToolContext::new(dir.path()).with_session_id("parent_weak_1");

        // spawn_agent: omitted role defaults to "Subagent", task alias for prompt
        let sp1 = reg.execute("spawn_agent", &ctx, json!({"task": "Check status"}));
        assert!(!sp1.is_error, "spawn_agent failed: {:?}", sp1.payload);
        assert_eq!(sp1.payload.to_model_value()["role"], "Subagent");

        // spawn_agent: name alias for role, instructions alias for prompt
        let sp2 = reg.execute(
            "spawn_agent",
            &ctx,
            json!({"name": "Helper", "instructions": "Verify logs"}),
        );
        assert!(!sp2.is_error, "spawn_agent alias failed: {:?}", sp2.payload);
        assert_eq!(sp2.payload.to_model_value()["role"], "Helper");

        // delegate_expert: role alias for expert, message alias for prompt
        let del = reg.execute(
            "delegate_expert",
            &ctx,
            json!({"role": "Auditor", "message": "Review diff"}),
        );
        assert!(!del.is_error, "delegate_expert alias failed: {:?}", del.payload);
        assert_eq!(del.payload.to_model_value()["role"], "Auditor");

        // task_control: action aliases (status -> read, send -> send_message, cancel -> stop), id alias, wait_mode normalization
        let tid = sp1.payload.to_model_value()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        let read_res = reg.execute(
            "task_control",
            &ctx,
            json!({"action": " STATUS ", "id": tid}),
        );
        assert!(!read_res.is_error, "status alias failed: {:?}", read_res.payload);
        assert_eq!(read_res.payload.to_model_value()["task_id"], tid);

        let wait_res = reg.execute(
            "task_control",
            &ctx,
            json!({"action": "wait", "id": tid, "wait_mode": " ANY ", "wait_ms": 100}),
        );
        assert!(!wait_res.is_error, "wait_mode norm failed: {:?}", wait_res.payload);

        // Background task to exercise send + cancel aliases
        release.store(false, Ordering::SeqCst);
        let bg = reg.execute(
            "spawn_agent",
            &ctx,
            json!({"agent": "Worker", "message": "Long task", "background": true}),
        );
        assert!(!bg.is_error);
        let bg_id = bg.payload.to_model_value()["task_id"]
            .as_str()
            .unwrap()
            .to_string();

        let send_res = reg.execute(
            "task_control",
            &ctx,
            json!({"action": "send", "id": bg_id, "message": "ping"}),
        );
        assert!(!send_res.is_error, "send alias failed: {:?}", send_res.payload);

        release.store(true, Ordering::SeqCst);
        let cancel_res = reg.execute(
            "task_control",
            &ctx,
            json!({"action": "cancel", "id": bg_id}),
        );
        assert!(!cancel_res.is_error, "cancel alias failed: {:?}", cancel_res.payload);
    }

    #[test]
    fn task_control_scopes_all_actions_to_caller_session_and_wakes_wait_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let caller = Arc::new(BlockingCaller {
            release: Arc::clone(&release),
            reply: "done".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store, caller));
        mgr.configure_parent(
            test_route(),
            EffectivePolicy {
                profile: PermissionProfile::AllowAll,
                workspace_trusted: true,
                network_allowed: true,
                rules: Vec::new(),
                plan_mode: false,
            },
        );

        let mut reg = ToolRegistry::default();
        register_subagent_tools(&mgr, &mut reg);

        let ctx_a = ToolContext::new(dir.path()).with_session_id("sess-owner-A");
        let ctx_b = ToolContext::new(dir.path()).with_session_id("sess-owner-B");

        let spawn_a = reg.execute(
            "spawn_agent",
            &ctx_a,
            json!({"role": "WorkerA", "task": "Long work A", "background": true}),
        );
        assert!(!spawn_a.is_error);
        let task_a = spawn_a.payload.to_model_value()["task_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Session B must NOT see or control Session A's subagent
        let list_b = reg.execute("task_control", &ctx_b, json!({"action": "list"}));
        assert!(!list_b.is_error);
        assert_eq!(list_b.payload.to_model_value()["count"], 0);

        for cross_call in [
            json!({"action": "read", "task_id": task_a}),
            json!({"action": "stop", "task_id": task_a}),
            json!({"action": "send_message", "task_id": task_a, "message": "hijack"}),
            json!({"action": "wait", "task_id": task_a, "wait_ms": 200}),
            json!({"action": "wait", "task_ids": [task_a], "wait_ms": 200}),
        ] {
            let res = reg.execute("task_control", &ctx_b, cross_call.clone());
            assert!(
                res.is_error,
                "cross-session task_control MUST be rejected: {cross_call}"
            );
        }

        // Session A can list and read its own subagent
        let list_a = reg.execute("task_control", &ctx_a, json!({"action": "list"}));
        assert_eq!(list_a.payload.to_model_value()["count"], 1);
        let read_a = reg.execute("task_control", &ctx_a, json!({"action": "read", "task_id": task_a}));
        assert!(!read_a.is_error);

        // Parent cancellation wakes wait_many immediately instead of blocking for 60s
        let parent_cancel = Arc::new(AtomicBool::new(false));
        let mut ctx_a_cancel = ToolContext::new(dir.path()).with_session_id("sess-owner-A");
        ctx_a_cancel.cancel = Some(Arc::clone(&parent_cancel));
        let cancel_trigger = Arc::clone(&parent_cancel);
        let trigger_handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            cancel_trigger.store(true, Ordering::SeqCst);
        });

        let started = Instant::now();
        let wait_res = reg.execute(
            "task_control",
            &ctx_a_cancel,
            json!({"action": "wait", "task_ids": [task_a], "wait_ms": 60_000}),
        );
        let elapsed = started.elapsed();
        trigger_handle.join().unwrap();
        assert!(wait_res.is_error, "cancelled wait should return error");
        assert!(
            elapsed < Duration::from_secs(2),
            "wait_many should wake quickly on parent cancel, took {elapsed:?}"
        );

        // Clean up background subagent
        release.store(true, Ordering::SeqCst);
        let _ = mgr.stop(&task_a);
    }

    #[test]
    fn p1_11_unwinding_worker_does_not_resurrect_deleted_durable_task() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let caller = Arc::new(BlockingCaller {
            release: Arc::clone(&release),
            reply: "finished late".into(),
        });
        let mgr = Arc::new(SubagentManager::new(store.clone(), caller));
        mgr.configure_parent(test_route(), test_policy());

        let ctx = ToolContext::new(dir.path()).with_session_id("parent-delete-race");
        let snap = mgr
            .spawn(&ctx, "worker".into(), String::new(), "work".into(), true, 4)
            .unwrap();
        assert!(
            store
                .get_module_record::<SubagentTaskSnapshot>("durable_task", &snap.task_id)
                .unwrap()
                .is_some()
        );

        // Delete parent session tree in store and forget in-memory workers while worker is still blocked.
        let _ = store.delete_module_record("durable_task", &snap.task_id);
        mgr.forget_deleted_parent("parent-delete-race");

        // Now release the blocked worker so its completion path unwinds.
        release.store(true, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(120));

        // The unwinding worker MUST NOT resurrect the deleted durable_task record.
        assert!(
            store
                .get_module_record::<SubagentTaskSnapshot>("durable_task", &snap.task_id)
                .unwrap()
                .is_none(),
            "deleted durable_task must not be resurrected by unwinding subagent thread"
        );
    }
}
