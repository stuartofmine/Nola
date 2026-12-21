// SPDX-License-Identifier: Apache-2.0
//! Real Subagent & Expert Delegation Runtime (`SubagentManager`):
//! Spawns actual child `AgentEngine` executions (foreground or background threads),
//! supports Condvar-signaled parallel `wait` (`any` / `all`), isolated Git worktrees,
//! stall watchdog timeouts, crash/orphan reconciliation, reactive parent inbox delivery,
//! and full custom `ToolRegistry` inheritance.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use nola_store::Store;
use nola_tools::workspace_isolation::{
    acquire_isolated_workspace, release_isolated_workspace, repo_git_lock, IsolatedWorkspace,
    IsolationBackend,
};
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, CapabilityDomain, ExecutionTargetSpec, ExpertPeer, FrozenSystemBlock,
    HostCapabilities, ModelRouteConfig, ModelTier, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::catalog::ForceToolSet;
use crate::cluster_bus::{register_cluster_tools, ClusterBlackboard, ClusterBus};
use crate::hooks::HookRunner;
use crate::loop_runner::{
    AgentEngine, AgentEvent, AgentRunConfig, ModelCaller, SourceDeliveryCheck,
};
use crate::middleware::ApprovalCallback;
use crate::policy::EffectivePolicy;

const DEFAULT_MAX_CONCURRENT_SUBAGENTS: usize = 64;
const MAX_RETAINED_FINISHED_SUBAGENTS: usize = 256;
const DEFAULT_SUBAGENT_TIMEOUT_SECS: u64 = 600;
const DEFAULT_SUBAGENT_MAX_DEPTH: u8 = 2;
const HARD_MAX_SUBAGENT_DEPTH: u8 = 3;

fn max_concurrent_subagents() -> usize {
    std::env::var("NOLA_MAX_CONCURRENT_SUBAGENTS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_SUBAGENTS)
        .clamp(1, 128)
}

fn default_subagent_max_depth() -> u8 {
    DEFAULT_SUBAGENT_MAX_DEPTH
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    #[serde(default)]
    pub depth: u8,
    #[serde(default = "default_subagent_max_depth")]
    pub max_depth: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// Optional extended options for spawning a subagent.
#[derive(Debug, Clone)]
pub struct SubagentSpawnOptions {
    pub model_override: Option<String>,
    pub execution_backend: Option<String>,
    pub model_tier: Option<ModelTier>,
    pub reasoning_effort: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub worktree: bool,
    pub timeout_secs: Option<u64>,
    pub cluster_id: Option<String>,
    pub depth: u8,
    pub max_depth: u8,
    pub isolation: Option<String>,
}

impl Default for SubagentSpawnOptions {
    fn default() -> Self {
        Self {
            model_override: None,
            execution_backend: None,
            model_tier: None,
            reasoning_effort: None,
            allowed_tools: None,
            worktree: false,
            timeout_secs: None,
            cluster_id: None,
            depth: 0,
            max_depth: DEFAULT_SUBAGENT_MAX_DEPTH,
            isolation: None,
        }
    }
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
    isolated_workspace: Option<IsolatedWorkspace>,
}

/// Manages real child subagent executions backed by `AgentEngine`.
pub struct SubagentManager {
    store: Store,
    caller: Arc<dyn ModelCaller>,
    cluster_bus: Arc<ClusterBus>,
    cluster_blackboard: Arc<ClusterBlackboard>,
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
    atif_recorder: Mutex<Option<Arc<crate::atif::AtifRecorder>>>,
    observer: Mutex<Option<SubagentObserver>>,
    tasks: Mutex<BTreeMap<String, Arc<SubagentEntry>>>,
    reserved_slots: AtomicUsize,
    completion_signal: Arc<(Mutex<u64>, Condvar)>,
}

impl SubagentManager {
    pub fn new(store: Store, caller: Arc<dyn ModelCaller>) -> Self {
        let cluster_bus = Arc::new(ClusterBus::new(store.clone()));
        let cluster_blackboard = Arc::new(ClusterBlackboard::new(store.clone()));
        Self {
            store,
            caller,
            cluster_bus,
            cluster_blackboard,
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
            atif_recorder: Mutex::new(None),
            observer: Mutex::new(None),
            tasks: Mutex::new(BTreeMap::new()),
            reserved_slots: AtomicUsize::new(0),
            completion_signal: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    /// Access the shared P2P `ClusterBus` for multi-agent cluster messaging.
    pub fn cluster_bus(&self) -> Arc<ClusterBus> {
        Arc::clone(&self.cluster_bus)
    }

    /// Access the shared `ClusterBlackboard` for transactional cluster state and path claims.
    pub fn cluster_blackboard(&self) -> Arc<ClusterBlackboard> {
        Arc::clone(&self.cluster_blackboard)
    }

    /// Attach or replace the backing store used to persist durable subagent snapshots.
    pub fn with_store(mut self, store: Store) -> Self {
        self.cluster_bus = Arc::new(ClusterBus::new(store.clone()));
        self.cluster_blackboard = Arc::new(ClusterBlackboard::new(store.clone()));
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

    /// Attach an ATIF trajectory recorder so spawned subagents embed their trajectories.
    pub fn with_atif_recorder(self, recorder: Arc<crate::atif::AtifRecorder>) -> Self {
        *self.atif_recorder.lock().unwrap() = Some(recorder);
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

    fn notify_completion(&self) {
        notify_completion_signal(&self.completion_signal);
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
                ..SubagentSpawnOptions::default()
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
                        domain_ask_patterns: Vec::new(),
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
        let is_ad_hoc_subagent = expert_settings.is_none();
        let expert_model = expert_settings.and_then(expert_model_override);
        let expert_effort = reasoning_effort.or_else(|| expert_settings.and_then(expert_reasoning_effort));
        let call_spec = ExecutionTargetSpec {
            execution_backend: options.execution_backend.clone(),
            model_tier: options.model_tier,
            model: options.model_override.clone(),
            reasoning_effort: options.reasoning_effort.clone(),
        };
        let has_call_spec = call_spec.execution_backend.is_some()
            || call_spec.model_tier.is_some()
            || call_spec.model.is_some()
            || call_spec.reasoning_effort.is_some();
        let resolved_target = crate::expert_executor::resolve_execution_target(
            &self.caller,
            &self.store,
            &mut route,
            has_call_spec.then_some(&call_spec),
            expert_settings,
            expert_model,
            expert_effort,
            &ctx.workspace_root,
            ctx.network_allowed && policy.network_allowed,
            is_ad_hoc_subagent,
        )?;
        let caller = resolved_target.caller;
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
        let parent_snap = parent_task_id
            .as_deref()
            .and_then(|pid| self.read(pid).ok());
        if parent_task_id.is_some() && parent_snap.is_none() {
            return Err("parent subagent task no longer exists; cannot spawn nested subagent".into());
        }
        let requested_max_depth = if options.max_depth == 0 {
            DEFAULT_SUBAGENT_MAX_DEPTH
        } else {
            options.max_depth
        }
        .min(HARD_MAX_SUBAGENT_DEPTH);
        let (child_depth, effective_max_depth) = if let Some(ref psnap) = parent_snap {
            let parent_cap = if psnap.max_depth == 0 {
                DEFAULT_SUBAGENT_MAX_DEPTH
            } else {
                psnap.max_depth
            };
            let max_d = parent_cap.min(requested_max_depth).min(HARD_MAX_SUBAGENT_DEPTH);
            (psnap.depth.saturating_add(1), max_d)
        } else {
            (options.depth, requested_max_depth)
        };
        if child_depth >= effective_max_depth {
            return Err(format!(
                "maximum subagent recursion depth ({effective_max_depth}) reached"
            ));
        }

        let max_concurrent = max_concurrent_subagents();
        let (mut slot_guard, task_id) = {
            let tasks_guard = self.tasks.lock().unwrap();
            let active_count = tasks_guard
                .values()
                .filter(|e| e.snapshot.lock().unwrap().status == TaskStatus::Running)
                .count();
            if active_count + self.reserved_slots.load(Ordering::SeqCst) >= max_concurrent {
                return Err(format!(
                    "maximum {max_concurrent} concurrent subagents reached"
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

        // Prevent cross-conversation cluster_id spoofing:
        // - Nested subagents ALWAYS inherit their parent's cluster_id.
        // - Root sessions ALWAYS namespace under `cluster_{parent_session_id}`.
        let resolved_cluster_id = if let Some(ref psnap) = parent_snap {
            psnap
                .cluster_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("cluster_{}", psnap.task_id))
        } else if let Some(sid) = parent_session_id.as_deref() {
            format!("cluster_{sid}")
        } else {
            format!("cluster_{task_id}")
        };

        // Optional isolated workspace provisioning (Git worktree, CoW reflink, or LayerFS)
        let (worktree_path, branch, isolated_workspace, effective_isolation) =
            acquire_task_isolation(
                &ctx.workspace_root,
                &task_id,
                options.worktree,
                options.isolation.as_deref(),
            )?;

        let cancel = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let inbox = Arc::new(Mutex::new(Vec::new()));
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
        let check_parent_task_id = parent_task_id.clone();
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
            model: Some(resolved_target.resolved_model.clone()),
            active_tool: None,
            last_event_summary: Some("Starting".into()),
            cluster_id: Some(resolved_cluster_id.clone()),
            depth: child_depth,
            max_depth: effective_max_depth,
            isolation: effective_isolation,
            execution_backend: Some(resolved_target.execution_backend.clone()),
            resolved_model: Some(resolved_target.resolved_model.clone()),
            reasoning_effort: resolved_target.reasoning_effort.clone(),
        };
        let live_observer = self.observer.lock().unwrap().clone();
        let entry = Arc::new(SubagentEntry {
            snapshot: Mutex::new(initial_snap.clone()),
            cancel: Arc::clone(&cancel),
            deleted: Arc::new(AtomicBool::new(false)),
            timed_out: Arc::clone(&timed_out),
            worktree_cleaned: Arc::new(Once::new()),
            inbox: Arc::clone(&inbox),
            repo_root: ctx.workspace_root.clone(),
            worktree_path: worktree_path.clone(),
            branch: branch.clone(),
            isolated_workspace,
        });
        {
            let mut tasks_guard = self.tasks.lock().unwrap();
            if let Some(ref pid) = check_parent_task_id {
                let parent_still_running = tasks_guard.get(pid).is_some_and(|pe| {
                    let ps = pe.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    ps.status == TaskStatus::Running
                        && !ps.cancelling
                        && !pe.cancel.load(Ordering::SeqCst)
                });
                if !parent_still_running {
                    drop(tasks_guard);
                    cleanup_worktree_if_terminal(&entry, &TaskStatus::Stopped);
                    return Err(
                        "parent subagent task is stopping or no longer running; cannot spawn nested subagent"
                            .into(),
                    );
                }
            }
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
        let _ = self
            .store
            .put_module_record("durable_task", &task_id, &initial_snap);
        self.emit_observer_snapshot(&initial_snap);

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
            inherited.clear_documents();
            inherited.interactive_user_input = false;
            inherited.permission_profile = policy.profile;
            inherited
        };
        if !parent_sid_trimmed.is_empty() {
            policy.apply_durable_grants(&self.store, parent_sid_trimmed, &child_ctx.workspace_root);
        }
        let allow_nested_spawn = child_depth.saturating_add(1) < effective_max_depth;
        if allow_nested_spawn {
            self.configure_parent_for(
                &session_id,
                ParentSessionConfig {
                    route: route.clone(),
                    policy: policy.clone(),
                    hooks: hooks.clone(),
                    parent_cancel: Some(Arc::clone(&cancel)),
                    approval_callback: approval_callback.clone(),
                    tool_factory: tool_factory.clone(),
                },
            );
            self.set_parent_inbox_for(&session_id, Arc::clone(&inbox));
        }

        let child_entry = Arc::clone(&entry);
        let panic_entry = Arc::clone(&entry);
        let ev_last_activity = Arc::clone(&last_activity);
        let signal_done = Arc::clone(&self.completion_signal);
        let allowed_tools = options.allowed_tools;
        let source_delivery_check = *self.source_delivery_check.lock().unwrap();
        let child_atif = self.atif_recorder.lock().unwrap().as_ref().map(|parent| {
            parent.spawn_subagent(
                format!("subagent-{task_id}"),
                session_id.clone(),
                role.clone(),
                route.model.clone(),
                &task_prompt,
            )
        });
        let expert_sets = expert_settings.map(crate::toolsets::expert_toolset_ids).unwrap_or_default();
        let cluster_bus = Arc::clone(&self.cluster_bus);
        let cluster_blackboard = Arc::clone(&self.cluster_blackboard);
        let child_cluster_id = resolved_cluster_id.clone();
        let cleanup_cluster_id = resolved_cluster_id;
        let child_agent_id = task_id.clone();
        let cleanup_task_id = task_id.clone();
        let mgr_for_child = Arc::clone(self);
        let mgr_for_cleanup = Arc::clone(self);
        let cleanup_session_id = session_id.clone();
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
                let allow_nested_by_filter = allowed_tools.as_ref().is_none_or(|allow| {
                    allow.iter().any(|a| a == "*" || a == "spawn_agent")
                });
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
                crate::toolsets::apply_active_toolsets(&store, &mut reg, &expert_sets);
                // Every child in a cluster receives P2P messaging and shared blackboard tools.
                register_cluster_tools(
                    cluster_bus,
                    cluster_blackboard,
                    child_cluster_id,
                    child_agent_id,
                    &mut reg,
                );
                // Superagent hierarchical recursion: leads below `max_depth - 1` can spawn
                // and control their own child workers.
                if allow_nested_spawn && allow_nested_by_filter {
                    reg.register(Arc::new(SpawnAgentTool {
                        mgr: Arc::clone(&mgr_for_child),
                    }));
                    reg.register(Arc::new(TaskControlTool {
                        mgr: Arc::clone(&mgr_for_child),
                    }));
                }
                let child_registry = Arc::new(reg);
                let mut engine = AgentEngine::new(store, child_registry, caller);
                if let Some(check) = source_delivery_check {
                    engine = engine.with_source_delivery_check(check);
                }
                if let Some(rec) = child_atif {
                    engine = engine.with_atif_recorder(rec);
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
                let touch_activity = || {
                    if let Ok(mut act) = ev_last_activity.lock() {
                        *act = Instant::now();
                    }
                };
                let mut persist_if_due = |snap: &SubagentTaskSnapshot| {
                    let tool_changed = snap.active_tool != last_persisted_tool;
                    if snap.status == TaskStatus::Running
                        && (tool_changed || last_persisted_at.elapsed() >= Duration::from_millis(500))
                    {
                        last_persisted_at = Instant::now();
                        last_persisted_tool = snap.active_tool.clone();
                        if !ev_entry.deleted.load(Ordering::SeqCst) {
                            let _ = ev_store.put_module_record("durable_task", &ev_task_id, snap);
                        }
                    }
                };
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
                            touch_activity();
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                if !model.is_empty() {
                                    snap.model = Some(model.clone());
                                    snap.resolved_model = Some(model);
                                }
                                snap.last_event_summary = Some("Thinking".into());
                                updated_snap = Some(snap.clone());
                            }
                        }
                        AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } => {
                            touch_activity();
                        }
                        AgentEvent::ToolStarted { name, .. } => {
                            touch_activity();
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                snap.steps = snap.steps.saturating_add(1);
                                snap.active_tool = Some(name.clone());
                                snap.last_event_summary = Some(format!("Running {name}"));
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref snap) = updated_snap {
                                persist_if_due(snap);
                            }
                        }
                        AgentEvent::ToolFinished {
                            name,
                            is_error,
                            summary,
                            ..
                        } => {
                            touch_activity();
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
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref snap) = updated_snap {
                                persist_if_due(snap);
                            }
                        }
                        _ => {}
                    }
                    if let (Some(obs), Some(snap)) = (ev_observer.as_ref(), updated_snap) {
                        obs(snap);
                    }
                });
                let mut snap = child_entry.snapshot.lock().unwrap().clone();
                snap.active_tool = None;
                snap.cancelling = false;
                let (res_cancelled, res_err) = match run_res {
                    Ok(res) => {
                        snap.output = res.final_text;
                        snap.steps = res.steps.max(snap.steps);
                        (res.cancelled, res.stop_reason)
                    }
                    Err(e) => (false, Some(e.to_string())),
                };
                if timed_out.load(Ordering::SeqCst) {
                    snap.status = TaskStatus::Failed;
                    snap.error = Some(format!(
                        "subagent exceeded stall watchdog timeout ({timeout_secs}s)"
                    ));
                    snap.last_event_summary = Some("Timed out".into());
                } else if res_cancelled || cancel.load(Ordering::SeqCst) {
                    snap.status = TaskStatus::Stopped;
                    snap.last_event_summary = Some("Stopped".into());
                } else if let Some(err) = res_err {
                    snap.status = TaskStatus::Failed;
                    snap.error = Some(err);
                    snap.last_event_summary = Some("Failed".into());
                } else {
                    snap.status = TaskStatus::Completed;
                    snap.last_event_summary = Some("Completed".into());
                }
                snap.ended_at_ms.get_or_insert_with(now_ms);
                snap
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

            if allow_nested_spawn {
                mgr_for_cleanup.clear_parent_for(&cleanup_session_id);
            }

            let _ = mgr_for_cleanup
                .cluster_blackboard
                .release_all_for_owner(&cleanup_cluster_id, &cleanup_task_id);

            cleanup_worktree_if_terminal(&panic_entry, &completed_snap.status);

            if let Some(ref obs) = done_observer {
                obs(completed_snap);
            }

            notify_completion_signal(&signal_done);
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

    /// Collect `parent_session_id`, all descendant child `session_id`s, and all
    /// `SubagentTaskSnapshot`s in that subtree using the indexed
    /// `idx_module_durable_task_parent` SQLite index merged with live in-memory `self.tasks`.
    fn collect_subtree_tasks_and_sessions(
        &self,
        parent_session_id: &str,
    ) -> (HashSet<String>, Vec<SubagentTaskSnapshot>) {
        let mem_snaps: Vec<SubagentTaskSnapshot> = {
            let guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .values()
                .map(|entry| entry.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .collect()
        };

        let mut visited_sessions = HashSet::new();
        visited_sessions.insert(parent_session_id.to_string());
        let mut frontier: Vec<String> = vec![parent_session_id.to_string()];
        let mut by_id: BTreeMap<String, SubagentTaskSnapshot> = BTreeMap::new();

        while !frontier.is_empty() && visited_sessions.len() < 10_000 {
            let owner_refs: Vec<&str> = frontier.iter().map(String::as_str).collect();
            let frontier_set: HashSet<&str> = owner_refs.iter().copied().collect();
            let db_children = self
                .store
                .list_module_records_matching::<SubagentTaskSnapshot>(
                    "durable_task",
                    "$.parent_session_id",
                    &owner_refs,
                )
                .unwrap_or_default();

            let mut next_frontier = Vec::new();
            for snap in db_children {
                if !snap.session_id.is_empty() && visited_sessions.insert(snap.session_id.clone()) {
                    next_frontier.push(snap.session_id.clone());
                }
                by_id.insert(snap.task_id.clone(), snap);
            }
            for snap in &mem_snaps {
                if snap
                    .parent_session_id
                    .as_deref()
                    .is_some_and(|pid| frontier_set.contains(pid))
                {
                    if !snap.session_id.is_empty()
                        && visited_sessions.insert(snap.session_id.clone())
                    {
                        next_frontier.push(snap.session_id.clone());
                    }
                    by_id.insert(snap.task_id.clone(), snap.clone());
                }
            }
            frontier = next_frontier;
        }

        let mut items: Vec<SubagentTaskSnapshot> = by_id.into_values().collect();
        items.sort_by(|a, b| {
            a.started_at_ms
                .cmp(&b.started_at_ms)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        (visited_sessions, items)
    }

    /// List all subagent task snapshots belonging to `parent_session_id` (including
    /// nested descendants in its parent chain / cluster subtree).
    pub fn list_for_parent(&self, parent_session_id: &str) -> Vec<SubagentTaskSnapshot> {
        self.collect_subtree_tasks_and_sessions(parent_session_id).1
    }

    /// Returns true if `caller_session` is the direct parent or an ancestor in the
    /// parent chain / cluster of `target`.
    pub fn is_ancestor_or_owner(&self, caller_session: &str, target: &SubagentTaskSnapshot) -> bool {
        if target.parent_session_id.as_deref() == Some(caller_session) {
            return true;
        }
        // Walk up the parent_session_id chain (bounded to prevent any cycle).
        let mut cursor_parent = target.parent_session_id.clone();
        let mut visited = HashSet::new();
        for _ in 0..8 {
            let Some(psid) = cursor_parent.take() else {
                break;
            };
            if psid == caller_session {
                return true;
            }
            if !visited.insert(psid.clone()) {
                break;
            }
            let Some(ptask_id) = psid.strip_prefix("sub_") else {
                break;
            };
            if let Ok(psnap) = self.read(ptask_id) {
                if psnap.parent_session_id.as_deref() == Some(caller_session) {
                    return true;
                }
                cursor_parent = psnap.parent_session_id;
            }
        }
        // Cluster-scoped root-session check: a root session (non-subagent) owns tasks in its
        // own `cluster_{caller_session}` namespace; nested subagents rely strictly on the
        // parent-chain walk above (no sibling takeover by depth).
        if !caller_session.starts_with("sub_") {
            if let Some(target_cid) = target.cluster_id.as_deref() {
                if target_cid == format!("cluster_{caller_session}") {
                    return true;
                }
            }
        }
        false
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
            let map = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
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

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(50, 300_000));
        let (lock, cvar) = &*self.completion_signal;

        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                return Err("wait cancelled".into());
            }
            let observed_seq = *lock.lock().unwrap_or_else(|e| e.into_inner());
            let snapshots: Vec<SubagentTaskSnapshot> = task_ids
                .iter()
                .zip(entries.iter())
                .map(|(id, entry)| match entry {
                    Some(e) => e.snapshot.lock().unwrap_or_else(|p| p.into_inner()).clone(),
                    None => {
                        let mut snap = self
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
                                cluster_id: None,
                                depth: 0,
                                max_depth: DEFAULT_SUBAGENT_MAX_DEPTH,
                                isolation: None,
                                execution_backend: None,
                                resolved_model: None,
                                reasoning_effort: None,
                            });
                        // No live in-memory worker exists for this task; if SQLite still says
                        // Running (orphaned after restart/crash), mark Interrupted immediately
                        // instead of blocking on a Condvar that can never be notified.
                        if snap.status == TaskStatus::Running {
                            snap.status = TaskStatus::Interrupted;
                            snap.cancelling = false;
                            snap.ended_at_ms = Some(now_ms());
                            if snap.error.is_none() {
                                snap.error = Some(
                                    "background task is no longer running in this runtime".into(),
                                );
                            }
                            let _ = self.store.put_module_record("durable_task", id, &snap);
                        }
                        snap
                    }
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
                remaining.min(Duration::from_millis(200))
            };
            let seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *seq == observed_seq {
                let _ = cvar
                    .wait_timeout(seq, wait_slice)
                    .unwrap_or_else(|e| e.into_inner());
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
        self.notify_completion();
        if let Some(ref snap) = cancelling_snap {
            self.emit_observer_snapshot(snap);
        }
        // Recursively stop any background child/grandchild subagents spawned by this task.
        let _ = self.stop_all_for_parent(&format!("sub_{task_id}"));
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

        cleanup_worktree_if_terminal(&entry, &snap.status);
        let _ = entry.timed_out.load(Ordering::Relaxed);
        Ok(snap)
    }

    /// Stop an in-memory running subagent task, or if the task is not in memory (e.g., orphaned
    /// across a process restart), mark a persisted `Running` SQLite `durable_task` record as `Stopped`.
    pub fn stop_or_mark_cancelled(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        if self.tasks.lock().unwrap().contains_key(task_id) {
            return self.stop(task_id);
        }
        let mut snap = self
            .store
            .get_module_record::<SubagentTaskSnapshot>("durable_task", task_id)
            .ok()
            .flatten()
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if snap.status == TaskStatus::Running {
            mark_snapshot_stopped(&mut snap);
            let _ = self.store.put_module_record("durable_task", task_id, &snap);
            self.emit_observer_snapshot(&snap);
        }
        Ok(snap)
    }

    /// Stop every running subagent task in the descendant subtree of `parent_session_id`
    /// (direct children, grandchildren, etc.), clear their per-parent configs and inboxes,
    /// cancel all running workers in parallel with a single bounded wait (max 500ms), and
    /// mark any remaining `Running` SQLite `durable_task` records in the subtree as `Stopped`.
    pub fn stop_all_for_parent(&self, parent_session_id: &str) -> usize {
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent_session_id);
        for sid in &subtree_sessions {
            self.clear_parent_for(sid);
        }

        let running_entries: Vec<(String, Arc<SubagentEntry>)> = {
            let guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .filter_map(|(id, entry)| {
                    let snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    let in_subtree = snap
                        .parent_session_id
                        .as_deref()
                        .is_some_and(|pid| subtree_sessions.contains(pid));
                    (in_subtree && snap.status == TaskStatus::Running)
                        .then_some((id.clone(), Arc::clone(entry)))
                })
                .collect()
        };

        // Pass 1 (non-blocking): set ALL cancel flags immediately and mark cancelling.
        let mut observer_snaps = Vec::with_capacity(running_entries.len());
        if !running_entries.is_empty() {
            for (task_id, entry) in &running_entries {
                entry.cancel.store(true, Ordering::SeqCst);
                let mut snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                if snap.status == TaskStatus::Running && snap.ended_at_ms.is_none() {
                    snap.cancelling = true;
                    snap.last_event_summary = Some("Stopping…".into());
                    if !entry.deleted.load(Ordering::SeqCst) {
                        let _ = self
                            .store
                            .put_module_record("durable_task", task_id, &*snap);
                    }
                    observer_snaps.push(snap.clone());
                }
            }
            // Wake all watchdogs & waiters in one broadcast.
            self.notify_completion();
            for snap in &observer_snaps {
                self.emit_observer_snapshot(snap);
            }

            // Pass 2: wait in parallel with a single bounded timeout (max 500ms total).
            let deadline = Instant::now() + Duration::from_millis(500);
            let (lock, cvar) = &*self.completion_signal;
            let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let all_stopped = running_entries.iter().all(|(_, entry)| {
                    let snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    snap.ended_at_ms.is_some() || snap.status != TaskStatus::Running
                });
                let now = Instant::now();
                if all_stopped || now >= deadline {
                    break;
                }
                let (guard, _) = cvar
                    .wait_timeout(seq, deadline - now)
                    .unwrap_or_else(|e| e.into_inner());
                seq = guard;
            }
            drop(seq);
        }

        let mut stopped_ids = HashSet::new();
        for (task_id, entry) in &running_entries {
            let status = entry
                .snapshot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .status
                .clone();
            cleanup_worktree_if_terminal(entry, &status);
            stopped_ids.insert(task_id.clone());
        }

        // Mark any remaining `Running` SQLite `durable_task` records in the subtree as `Stopped`.
        let owner_refs: Vec<&str> = subtree_sessions.iter().map(String::as_str).collect();
        let persisted = self
            .store
            .list_module_records_matching::<SubagentTaskSnapshot>(
                "durable_task",
                "$.parent_session_id",
                &owner_refs,
            )
            .unwrap_or_default();
        for mut snap in persisted {
            if snap.status == TaskStatus::Running && !stopped_ids.contains(&snap.task_id) {
                mark_snapshot_stopped(&mut snap);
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
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent);
        for sid in &subtree_sessions {
            self.clear_parent_for(sid);
        }
        self.tasks.lock().unwrap().retain(|_, entry| {
            let owned = entry
                .snapshot
                .lock()
                .unwrap()
                .parent_session_id
                .as_deref()
                .is_some_and(|pid| subtree_sessions.contains(pid));
            if owned {
                entry.deleted.store(true, Ordering::SeqCst);
                entry.cancel.store(true, Ordering::SeqCst);
            }
            !owned
        });
        self.notify_completion();
        if !parent.starts_with("sub_") {
            let cid = format!("cluster_{parent}");
            self.cluster_bus.cleanup_cluster(&cid);
            self.cluster_blackboard.cleanup_cluster(&cid);
        }
    }

    /// Stop all running subagent tasks in the descendant subtree of `parent_session_id`,
    /// remove them from memory, and delete all `durable_task` records and child `sub_*`
    /// sessions belonging to that subtree.
    pub fn cleanup_parent_session(&self, parent_session_id: &str) -> usize {
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent_session_id);
        {
            let guard = self.tasks.lock().unwrap();
            for entry in guard.values() {
                if entry
                    .snapshot
                    .lock()
                    .unwrap()
                    .parent_session_id
                    .as_deref()
                    .is_some_and(|pid| subtree_sessions.contains(pid))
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
                    let owned = snap
                        .parent_session_id
                        .as_deref()
                        .is_some_and(|pid| subtree_sessions.contains(pid));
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

        let owner_refs: Vec<&str> = subtree_sessions.iter().map(String::as_str).collect();
        let persisted = self
            .store
            .list_module_records_matching::<SubagentTaskSnapshot>(
                "durable_task",
                "$.parent_session_id",
                &owner_refs,
            )
            .unwrap_or_default();
        for snap in persisted {
            to_remove.entry(snap.task_id).or_insert(snap.session_id);
        }

        let removed_count = to_remove.len();
        for (task_id, child_sid) in to_remove {
            let _ = self.store.delete_module_record("durable_task", &task_id);
            if child_sid.starts_with("sub_") {
                let _ = self.store.delete_session(&child_sid);
            }
        }
        if !parent_session_id.starts_with("sub_") {
            let cid = format!("cluster_{parent_session_id}");
            self.cluster_bus.cleanup_cluster(&cid);
            self.cluster_blackboard.cleanup_cluster(&cid);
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

fn notify_completion_signal(signal: &(Mutex<u64>, Condvar)) {
    let (lock, cvar) = signal;
    let mut seq = lock.lock().unwrap();
    *seq = seq.wrapping_add(1);
    cvar.notify_all();
}

fn mark_snapshot_stopped(snap: &mut SubagentTaskSnapshot) {
    snap.status = TaskStatus::Stopped;
    snap.cancelling = false;
    snap.active_tool = None;
    snap.ended_at_ms.get_or_insert_with(now_ms);
    snap.last_event_summary = Some("Stopped".into());
}

fn has_deleted_files_in_sandbox(base_root: &Path, work_path: &Path) -> bool {
    let mut stack = vec![PathBuf::new()];
    while let Some(rel_dir) = stack.pop() {
        let cur_dir = if rel_dir.as_os_str().is_empty() {
            base_root.to_path_buf()
        } else {
            base_root.join(&rel_dir)
        };
        let Ok(entries) = std::fs::read_dir(&cur_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if matches!(
                name.to_str(),
                Some(".git" | ".nola" | ".nola-worktrees" | "target" | "node_modules")
            ) {
                continue;
            }
            let rel_path = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_dir() {
                if !work_path.join(&rel_path).exists() {
                    return true;
                }
                stack.push(rel_path);
            } else if ft.is_file() && std::fs::symlink_metadata(work_path.join(&rel_path)).is_err() {
                return true;
            }
        }
    }
    false
}

fn cleanup_worktree_if_terminal(entry: &SubagentEntry, status: &TaskStatus) {
    if matches!(status, TaskStatus::Stopped | TaskStatus::Completed | TaskStatus::Failed) {
        if let Some(ref iso) = entry.isolated_workspace {
            entry.worktree_cleaned.call_once(|| {
                if iso.work_path.exists()
                    && iso.collect_modified_files().is_ok_and(|files| files.is_empty())
                    && !has_deleted_files_in_sandbox(&iso.base_root, &iso.work_path)
                {
                    let _ = release_isolated_workspace(iso);
                }
            });
        } else if let (Some(ref wt_path), Some(ref branch)) = (&entry.worktree_path, &entry.branch) {
            entry.worktree_cleaned.call_once(|| {
                if wt_path.exists() && is_worktree_unmodified(&entry.repo_root, wt_path, branch) {
                    let _ = remove_task_worktree(&entry.repo_root, wt_path, branch);
                }
            });
        }
    }
}

fn isolation_backend_label(backend: IsolationBackend) -> &'static str {
    match backend {
        IsolationBackend::LayerFs => "layerfs",
        IsolationBackend::CowReflink => "cow",
        IsolationBackend::GitWorktree => "worktree",
    }
}

fn acquire_task_isolation(
    workspace_root: &Path,
    task_id: &str,
    worktree: bool,
    isolation_opt: Option<&str>,
) -> Result<
    (
        Option<PathBuf>,
        Option<String>,
        Option<IsolatedWorkspace>,
        Option<String>,
    ),
    String,
> {
    let iso_req = isolation_opt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    match iso_req.as_deref() {
        Some("cow" | "reflink" | "cow_reflink") => {
            let iso = acquire_isolated_workspace(
                workspace_root,
                task_id,
                Some(IsolationBackend::CowReflink),
            )?;
            let path = iso.work_path.clone();
            let label = isolation_backend_label(iso.backend).to_string();
            Ok((Some(path), None, Some(iso), Some(label)))
        }
        Some("layerfs" | "layer_fs") => {
            let iso = acquire_isolated_workspace(
                workspace_root,
                task_id,
                Some(IsolationBackend::LayerFs),
            )?;
            let path = iso.work_path.clone();
            let label = isolation_backend_label(iso.backend).to_string();
            Ok((Some(path), None, Some(iso), Some(label)))
        }
        Some("worktree" | "git_worktree" | "git") => {
            if is_git_repo(workspace_root) {
                let (wt_path, br) = create_task_worktree(workspace_root, task_id)?;
                Ok((Some(wt_path), Some(br), None, Some("worktree".to_string())))
            } else {
                Err("git worktree isolation requested on a non-Git workspace".to_string())
            }
        }
        Some("auto") => {
            if is_git_repo(workspace_root) {
                let (wt_path, br) = create_task_worktree(workspace_root, task_id)?;
                Ok((Some(wt_path), Some(br), None, Some("worktree".to_string())))
            } else {
                let iso = acquire_isolated_workspace(workspace_root, task_id, None)?;
                let path = iso.work_path.clone();
                let label = isolation_backend_label(iso.backend).to_string();
                Ok((Some(path), None, Some(iso), Some(label)))
            }
        }
        Some(other) => Err(format!(
            "unsupported isolation mode '{other}' (expected auto, worktree, cow, or layerfs)"
        )),
        None => {
            if worktree {
                if is_git_repo(workspace_root) {
                    let (wt_path, br) = create_task_worktree(workspace_root, task_id)?;
                    Ok((Some(wt_path), Some(br), None, Some("worktree".to_string())))
                } else {
                    let iso = acquire_isolated_workspace(workspace_root, task_id, None)?;
                    let path = iso.work_path.clone();
                    let label = isolation_backend_label(iso.backend).to_string();
                    Ok((Some(path), None, Some(iso), Some(label)))
                }
            } else {
                Ok((None, None, None, None))
            }
        }
    }
}

fn run_git_stdout(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    nola_tools::hide_console_window(&mut cmd);
    let out = cmd
        .current_dir(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn is_git_repo(workspace_root: &Path) -> bool {
    run_git_stdout(workspace_root, &["rev-parse", "--is-inside-work-tree"])
        .is_ok_and(|s| s.trim() == "true")
}

fn create_task_worktree(workspace_root: &Path, task_id: &str) -> Result<(PathBuf, String), String> {
    let lock = repo_git_lock(workspace_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let wt_parent = workspace_root.join(".nola").join("worktrees");
    std::fs::create_dir_all(&wt_parent)
        .map_err(|e| format!("failed to create worktree parent dir: {e}"))?;
    let wt_path = wt_parent.join(task_id);
    let branch = format!("nola-task-{task_id}");
    let wt_str = wt_path.to_string_lossy().into_owned();
    run_git_stdout(workspace_root, &["worktree", "add", "-b", &branch, "--", &wt_str])
        .map_err(|e| format!("git worktree add failed: {e}"))?;
    Ok((nola_tools::canonicalize_clean(&wt_path).unwrap_or(wt_path), branch))
}

fn is_worktree_unmodified(repo_root: &Path, wt_path: &Path, branch: &str) -> bool {
    run_git_stdout(wt_path, &["status", "--porcelain"]).is_ok_and(|s| s.trim().is_empty())
        && run_git_stdout(repo_root, &["rev-list", "--count", &format!("HEAD..{branch}")])
            .is_ok_and(|s| s.trim().parse::<u64>().unwrap_or(1) == 0)
}

fn remove_task_worktree(repo_root: &Path, wt_path: &Path, branch: &str) -> Result<(), String> {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let wt_str = wt_path.to_string_lossy().into_owned();
    run_git_stdout(repo_root, &["worktree", "remove", "--", &wt_str])?;
    run_git_stdout(repo_root, &["branch", "-d", branch])?;
    Ok(())
}

fn first_str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
}

fn format_spawn_outcome(
    snap: &SubagentTaskSnapshot,
    err_code: &str,
    subject: &str,
    default_fail_detail: &str,
) -> ToolExecutionResult {
    let payload = serde_json::to_value(snap).unwrap_or(json!({}));
    if matches!(snap.status, TaskStatus::Failed | TaskStatus::Stopped) {
        let detail = snap
            .error
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(default_fail_detail);
        ToolExecutionResult::err_structured(
            err_code,
            format!("{subject} -> {:?}: {detail}", snap.status),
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
            format!("{subject} -> {:?}{preview}", snap.status),
        )
    }
}

pub fn register_subagent_tools(mgr: &Arc<SubagentManager>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(SpawnAgentTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(ListExpertsTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(ListExecutionTargetsTool::new(mgr.store.clone())));
    registry.register(Arc::new(DelegateExpertTool {
        mgr: Arc::clone(mgr),
    }));
    registry.register(Arc::new(TaskControlTool {
        mgr: Arc::clone(mgr),
    }));
}

pub fn is_active_expert_record(v: &Value) -> bool {
    v.get("availability")
        .and_then(|a| a.as_str())
        .is_none_or(|a| {
            !a.eq_ignore_ascii_case("disabled") && !a.eq_ignore_ascii_case("archived")
        })
}

pub fn is_callable_expert_record(v: &Value) -> bool {
    let avail_ok = is_active_expert_record(v);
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

pub fn expert_model_override(raw: &Value) -> Option<&str> {
    [raw.get("model_override"), raw.pointer("/defaults/modelSelectionID")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|value| !value.is_empty())
}

fn parse_reasoning_effort_arg(args: &Value) -> Result<Option<String>, ToolExecutionResult> {
    let Some(raw) = first_str_arg(args, &["reasoning_effort"]) else {
        return Ok(None);
    };
    let normalized = raw.to_ascii_lowercase();
    match normalized.as_str() {
        "low" | "medium" | "high" | "max" => Ok(Some(normalized)),
        _ => Err(ToolExecutionResult::err_structured(
            "invalid_param",
            format!("invalid reasoning_effort '{raw}'; expected one of: low, medium, high, max"),
            None,
        )),
    }
}

pub fn expert_reasoning_effort(raw: &Value) -> Option<&str> {
    let configured = raw.pointer("/defaults/expertReasoningEffort").and_then(Value::as_str);
    nola_llm::normalized_wire_reasoning_effort(configured)
}

/// Resolve a saved `expert_peer` by `id` or `name` (case-insensitively) and return
/// `Some(backend)` when it is bound to a non-`"nola"` external execution backend.
pub fn lookup_expert_backend(store: &Store, expert_ref: &str) -> Option<String> {
    let normalized = expert_ref.trim().trim_start_matches('@');
    if normalized.is_empty() {
        return None;
    }
    let non_nola = |raw: &Value| -> Option<String> {
        let backend = crate::expert_executor::read_expert_backend(raw);
        let trimmed = backend.trim();
        (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("nola"))
            .then(|| trimmed.to_string())
    };
    if let Ok(Some(exact)) = store.get_module_record::<Value>("expert_peer", normalized) {
        return non_nola(&exact);
    }
    let records = store.list_module_records::<Value>("expert_peer").ok()?;
    records
        .iter()
        .filter(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(normalized))
                || record
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(normalized))
        })
        .find_map(non_nola)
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
                        "worktree": { "type": "boolean", "description": "Isolate execution in a dedicated git worktree or CoW sandbox (default false)" },
                        "isolation": { "type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Optional workspace isolation backend: auto, worktree, cow (APFS/Btrfs reflink), or layerfs" },
                        "cluster_id": { "type": "string", "description": "Optional cluster ID to group peer agents on the shared ClusterBus and ClusterBlackboard" },
                        "max_depth": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Maximum recursion depth for nested superagent spawning (default 2, max 3)" },
                        "timeout_secs": { "type": "integer", "description": "Watchdog timeout in seconds (default 600)" },
                        "execution_backend": { "type": "string", "enum": ["inherit", "nola", "codex", "claude_code", "antigravity", "opencode", "dsh"], "description": "Execution backend. Defaults to inherit (parent/expert). Explicit external backends are strictly isolated and never fall back to Nola." },
                        "model": { "type": "string", "description": "Optional explicit model ID, connection:model, profile ID, or external agent model override." },
                        "model_tier": { "type": "string", "enum": ["inherit", "fast", "balanced", "strong"], "description": "Semantic model tier for Nola subagents (use fast for high-volume read-only fan-out, strong for complex planning/review)." },
                        "reasoning_effort": { "type": "string", "enum": ["low", "medium", "high", "max"], "description": "Optional reasoning effort override for the subagent." }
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
        let explicit_expert = first_str_arg(&args, &["expert", "expert_id", "expert_name"]);
        let role_arg = first_str_arg(&args, &["role", "name", "agent"]);
        let Some(prompt) = first_str_arg(&args, &["prompt", "task", "instructions", "message"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let execution_backend = match first_str_arg(&args, &["execution_backend"]) {
            Some(raw) if raw.eq_ignore_ascii_case("inherit") => Some("inherit".to_string()),
            Some(raw) if raw.eq_ignore_ascii_case("nola") => Some("nola".to_string()),
            Some(raw) => match nola_types::ExternalAgentId::parse(raw) {
                Some(ext) => Some(ext.as_str().to_string()),
                None => {
                    return ToolExecutionResult::err_structured(
                        "invalid_param",
                        format!(
                            "unsupported execution_backend '{raw}'; expected one of: inherit, nola, codex, claude_code, antigravity, opencode, dsh"
                        ),
                        None,
                    );
                }
            },
            None => None,
        };
        let model_tier = match first_str_arg(&args, &["model_tier"]) {
            Some(raw) => match ModelTier::parse_strict(raw) {
                Ok(tier) => Some(tier),
                Err(err) => {
                    return ToolExecutionResult::err_structured("invalid_param", err, None);
                }
            },
            None => None,
        };
        let explicit_model = first_str_arg(&args, &["model"]).map(ToString::to_string);
        let explicit_effort = match parse_reasoning_effort_arg(&args) {
            Ok(v) => v,
            Err(err) => return err,
        };
        let explicit_sys = first_str_arg(&args, &["system_prompt"]).map(ToString::to_string);
        let explicit_tools: Option<Vec<String>> = args
            .get("allowed_tools")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                    .collect::<Vec<_>>()
            })
            .filter(|list| !list.is_empty());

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
        let (role, sys, allowed_tools) = if let Some((expert, raw)) = resolved_expert.as_ref() {
            let eff_sys = explicit_sys.unwrap_or_else(|| resolve_effective_expert_prompt(expert, raw));
            let configured = resolve_effective_expert_tools(expert, raw);
            let eff_tools = match (configured, explicit_tools) {
                (Some(saved), Some(requested)) if !saved.iter().any(|name| name == "*") => {
                    Some(saved.into_iter().filter(|name| {
                        requested.iter().any(|r| r == "*" || r == name)
                    }).collect())
                }
                (saved, requested) => requested.or(saved),
            };
            (expert.name.clone(), eff_sys, eff_tools)
        } else {
            (role_arg.unwrap_or("Subagent").to_string(), explicit_sys.unwrap_or_default(), explicit_tools)
        };
        let bg = args.get("background").and_then(Value::as_bool).unwrap_or(false);
        let max_steps = args.get("max_steps").and_then(Value::as_u64).filter(|&n| n > 0).unwrap_or(24) as usize;
        let worktree = args.get("worktree").and_then(Value::as_bool).unwrap_or(false);
        let isolation = first_str_arg(&args, &["isolation"]).map(ToString::to_string);
        let cluster_id = first_str_arg(&args, &["cluster_id"]).map(ToString::to_string);
        let max_depth = args
            .get("max_depth")
            .and_then(Value::as_u64)
            .map(|n| (n as u8).clamp(1, HARD_MAX_SUBAGENT_DEPTH))
            .unwrap_or(DEFAULT_SUBAGENT_MAX_DEPTH);
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).filter(|&n| n > 0);
        match self.mgr.spawn_with_reasoning(
            ctx,
            role,
            sys,
            prompt.to_string(),
            bg,
            max_steps,
            SubagentSpawnOptions {
                model_override: explicit_model,
                execution_backend,
                model_tier,
                reasoning_effort: explicit_effort,
                allowed_tools,
                worktree,
                timeout_secs,
                cluster_id,
                depth: 0,
                max_depth,
                isolation,
            },
            effort,
            resolved_expert.as_ref().map(|(_, raw)| raw),
        ) {
            Ok(snap) => format_spawn_outcome(
                &snap,
                "subagent_failed",
                &format!("Subagent {} ({})", snap.task_id, snap.role),
                "subagent did not complete",
            ),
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
                    "execution_backend": crate::expert_executor::read_expert_backend(&v),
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

/// Read-only discovery tool listing available execution backends, model tiers, and saved experts.
pub struct ListExecutionTargetsTool {
    store: Store,
}

impl ListExecutionTargetsTool {
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

impl ToolHandler for ListExecutionTargetsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "list_execution_targets".into(),
                description: "Discover available execution backends (Nola native and installed external CLI agents), configured model tiers (fast/balanced/strong), and saved callable experts so you can pick the right target for spawn_agent or delegate_expert.".into(),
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
        let payload = crate::expert_executor::list_execution_targets(&self.store);
        let backend_count = payload
            .get("backends")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_else(|| {
                usize::from(payload.get("nola").is_some())
                    + payload
                        .get("external_backends")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
            });
        let expert_count = payload
            .get("experts")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        ToolExecutionResult::ok_structured(
            payload,
            format!("Listed {backend_count} execution backend(s) and {expert_count} callable expert(s)"),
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
                        "worktree": { "type": "boolean", "description": "Isolate execution in a dedicated git worktree or CoW sandbox (default false)" },
                        "isolation": { "type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Optional workspace isolation backend: auto, worktree, cow, or layerfs" },
                        "timeout_secs": { "type": "integer", "description": "Watchdog timeout in seconds (default 600)" },
                        "model": { "type": "string", "description": "Optional explicit model ID, connection:model, profile ID, or external agent model override." },
                        "reasoning_effort": { "type": "string", "enum": ["low", "medium", "high", "max"], "description": "Optional reasoning effort override for the delegated expert." }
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
        let Some(name) = first_str_arg(&args, &["expert_name", "expert_id", "expert", "name", "role"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'expert_name'", None);
        };
        let Some(prompt) = first_str_arg(&args, &["prompt", "task", "instructions", "message"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let explicit_model = first_str_arg(&args, &["model"]).map(ToString::to_string);
        let explicit_effort = match parse_reasoning_effort_arg(&args) {
            Ok(v) => v,
            Err(err) => return err,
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
                    .filter_map(|v| v.get("name").and_then(Value::as_str))
                    .filter(|s| !s.is_empty())
                    .collect();
                let detail = if available.is_empty() {
                    format!("expert peer '{name}' not found (no saved experts exist)")
                } else {
                    format!("expert peer '{name}' not found; available experts: {}", available.join(", "))
                };
                return ToolExecutionResult::err_structured("expert_not_found", detail, None);
            }
            Err(msg) => return ToolExecutionResult::err_structured("expert_unavailable", msg, None),
        };
        let bg = args.get("background").and_then(Value::as_bool).unwrap_or(false);
        let worktree = args.get("worktree").and_then(Value::as_bool).unwrap_or(false);
        let isolation = first_str_arg(&args, &["isolation"]).map(ToString::to_string);
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).filter(|&n| n > 0);
        match self.mgr.spawn_with_reasoning(
            ctx,
            expert.name.clone(),
            resolve_effective_expert_prompt(&expert, &raw),
            prompt.to_string(),
            bg,
            24,
            SubagentSpawnOptions {
                model_override: explicit_model,
                reasoning_effort: explicit_effort,
                allowed_tools: resolve_effective_expert_tools(&expert, &raw),
                worktree,
                timeout_secs,
                isolation,
                ..SubagentSpawnOptions::default()
            },
            expert_reasoning_effort(&raw),
            Some(&raw),
        ) {
            Ok(snap) => format_spawn_outcome(
                &snap,
                "delegate_failed",
                &format!("Delegated to expert '{}'", expert.name),
                "delegated expert did not complete",
            ),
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
                        "wait_ms": { "type": "integer", "description": "Max wait in ms (default 30000, max 300000; wakes immediately when a task finishes — prefer 60000-180000 for long subagents instead of short polling)" },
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
                if !self.mgr.is_ancestor_or_owner(sid, &snap) {
                    return Err(format!("unknown task '{id}'"));
                }
            }
            Ok(snap)
        };

        let action = match first_str_arg(&args, &["action"])
            .unwrap_or("list")
            .to_ascii_lowercase()
            .as_str()
        {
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
        let task_id_arg = first_str_arg(&args, &["task_id", "id"]);
        let require_owned = |missing_msg: &str| -> Result<(&str, SubagentTaskSnapshot), ToolExecutionResult> {
            let Some(id) = task_id_arg else {
                return Err(ToolExecutionResult::err_structured("missing_param", missing_msg, None));
            };
            verify_owner(id)
                .map(|snap| (id, snap))
                .map_err(|e| ToolExecutionResult::err_structured("task_error", e, None))
        };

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
            "read" => match require_owned("missing 'task_id'") {
                Ok((id, s)) => ToolExecutionResult::ok_structured(
                    serde_json::to_value(&s).unwrap_or(json!({})),
                    format!("Read task {id} ({:?})", s.status),
                ),
                Err(err) => err,
            },
            "wait" => {
                let wait_ms = args.get("wait_ms").and_then(Value::as_u64).unwrap_or(30_000);
                let wait_mode = match first_str_arg(&args, &["wait_mode"])
                    .unwrap_or("all")
                    .to_ascii_lowercase()
                    .as_str()
                {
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
                if let Some(arr) = args.get("task_ids").and_then(Value::as_array) {
                    let ids: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect();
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
                            let finished = tasks.iter().filter(|s| s.status != TaskStatus::Running).count();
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
                    let (id, _) = match require_owned("missing 'task_id' or 'task_ids'") {
                        Ok(v) => v,
                        Err(err) => return err,
                    };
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
                let (id, _) = match require_owned("missing 'task_id'") {
                    Ok(v) => v,
                    Err(err) => return err,
                };
                match self.mgr.stop(id) {
                    Ok(s) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&s).unwrap_or(json!({})),
                        format!("Stopped task {id}"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            "send_message" => {
                let (id, _) = match require_owned("missing 'task_id'") {
                    Ok(v) => v,
                    Err(err) => return err,
                };
                let msg = args.get("message").and_then(Value::as_str).unwrap_or("").to_string();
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
