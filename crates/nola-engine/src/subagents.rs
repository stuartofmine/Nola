// SPDX-License-Identifier: AGPL-3.0-only
//! Real Subagent & Expert Delegation Runtime (`SubagentManager`):
//! child `AgentEngine` executions (foreground/background), Condvar-signaled parallel `wait`,
//! isolated Git worktrees/CoW/LayerFS, stall watchdog, orphan reconciliation, reactive parent inbox,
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
use crate::loop_runner::{AgentEngine, AgentEvent, AgentRunConfig, ModelCaller, SourceDeliveryCheck};
use crate::middleware::ApprovalCallback;
use crate::policy::EffectivePolicy;

const DEFAULT_MAX_CONCURRENT_SUBAGENTS: usize = 64;
const MAX_RETAINED_FINISHED_SUBAGENTS: usize = 256;
const DEFAULT_SUBAGENT_TIMEOUT_SECS: u64 = 600;
const DEFAULT_SUBAGENT_MAX_DEPTH: u8 = 2;
const HARD_MAX_SUBAGENT_DEPTH: u8 = 3;

fn max_concurrent_subagents() -> usize {
    std::env::var("NOLA_MAX_CONCURRENT_SUBAGENTS").ok().and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_SUBAGENTS).clamp(1, 128)
}
fn default_subagent_max_depth() -> u8 { DEFAULT_SUBAGENT_MAX_DEPTH }

pub type SubagentToolFactory = Arc<dyn Fn(&Path) -> ToolRegistry + Send + Sync>;
pub type SubagentObserver = Arc<dyn Fn(SubagentTaskSnapshot) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitMode { Any, All }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus { Running, Completed, Failed, Stopped, Interrupted }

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
            model_override: None, execution_backend: None, model_tier: None, reasoning_effort: None,
            allowed_tools: None, worktree: false, timeout_secs: None, cluster_id: None,
            depth: 0, max_depth: DEFAULT_SUBAGENT_MAX_DEPTH, isolation: None,
        }
    }
}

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
    allowed_tools: Option<Vec<String>>,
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
            store, caller, cluster_bus, cluster_blackboard,
            base_route: Mutex::new(None), base_policy: Mutex::new(None), base_hooks: Mutex::new(HookRunner::default()),
            parent_cancel: Mutex::new(None), parent_configs: Arc::new(Mutex::new(HashMap::new())),
            parent_inboxes: Arc::new(Mutex::new(HashMap::new())), default_parent_inbox: Arc::new(Mutex::new(None)),
            approval_callback: Mutex::new(None), tool_factory: Mutex::new(None),
            source_delivery_check: Mutex::new(None), atif_recorder: Mutex::new(None), observer: Mutex::new(None),
            tasks: Mutex::new(BTreeMap::new()), reserved_slots: AtomicUsize::new(0),
            completion_signal: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    pub fn cluster_bus(&self) -> Arc<ClusterBus> { Arc::clone(&self.cluster_bus) }
    pub fn cluster_blackboard(&self) -> Arc<ClusterBlackboard> { Arc::clone(&self.cluster_blackboard) }
    pub fn with_store(mut self, store: Store) -> Self {
        self.cluster_bus = Arc::new(ClusterBus::new(store.clone()));
        self.cluster_blackboard = Arc::new(ClusterBlackboard::new(store.clone()));
        self.store = store;
        self
    }
    pub fn with_parent_inbox(self, inbox: Arc<Mutex<Vec<String>>>) -> Self { *self.default_parent_inbox.lock().unwrap() = Some(inbox); self }
    pub fn set_parent_inbox(&self, inbox: Option<Arc<Mutex<Vec<String>>>>) { *self.default_parent_inbox.lock().unwrap() = inbox; }
    pub fn set_parent_inbox_for(&self, parent_session_id: &str, inbox: Arc<Mutex<Vec<String>>>) { self.parent_inboxes.lock().unwrap().insert(parent_session_id.to_string(), inbox); }
    pub fn clear_parent_inbox_for(&self, parent_session_id: &str) { self.parent_inboxes.lock().unwrap().remove(parent_session_id); }
    pub fn with_tool_factory(self, factory: SubagentToolFactory) -> Self { *self.tool_factory.lock().unwrap() = Some(factory); self }
    pub fn set_tool_factory(&self, factory: Option<SubagentToolFactory>) { *self.tool_factory.lock().unwrap() = factory; }
    pub fn with_source_delivery_check(self, check: SourceDeliveryCheck) -> Self { *self.source_delivery_check.lock().unwrap() = Some(check); self }
    pub fn with_atif_recorder(self, recorder: Arc<crate::atif::AtifRecorder>) -> Self { *self.atif_recorder.lock().unwrap() = Some(recorder); self }
    pub fn set_source_delivery_check(&self, check: Option<SourceDeliveryCheck>) { *self.source_delivery_check.lock().unwrap() = check; }
    pub fn set_observer(&self, observer: Option<SubagentObserver>) { *self.observer.lock().unwrap() = observer; }
    fn notify_completion(&self) { notify_completion_signal(&self.completion_signal); }
    fn emit_observer_snapshot(&self, snap: &SubagentTaskSnapshot) { if let Some(obs) = self.observer.lock().unwrap().clone() { obs(snap.clone()); } }
    pub fn configure_parent(&self, route: ModelRouteConfig, policy: EffectivePolicy) { *self.base_route.lock().unwrap() = Some(route); *self.base_policy.lock().unwrap() = Some(policy); }
    pub fn configure_parent_for(&self, parent_session_id: &str, cfg: ParentSessionConfig) { self.parent_configs.lock().unwrap().insert(parent_session_id.to_string(), cfg); }
    pub fn clear_parent_for(&self, parent_session_id: &str) { self.parent_configs.lock().unwrap().remove(parent_session_id); self.parent_inboxes.lock().unwrap().remove(parent_session_id); }
    pub fn configure_runtime(&self, hooks: HookRunner, parent_cancel: Option<Arc<AtomicBool>>) { *self.base_hooks.lock().unwrap() = hooks; *self.parent_cancel.lock().unwrap() = parent_cancel; }
    pub fn with_approval_callback(self, approval: ApprovalCallback) -> Self { *self.approval_callback.lock().unwrap() = Some(approval); self }
    pub fn set_approval_callback(&self, approval: Option<ApprovalCallback>) { *self.approval_callback.lock().unwrap() = approval; }

    pub fn reconcile_orphaned_tasks(&self) -> usize {
        let active_ids: HashSet<String> = self.tasks.lock().unwrap().iter()
            .filter_map(|(id, e)| (e.snapshot.lock().unwrap().status == TaskStatus::Running).then_some(id.clone())).collect();
        let mut reconciled = 0usize;
        for mut snap in self.store.list_module_records::<SubagentTaskSnapshot>("durable_task").unwrap_or_default() {
            if snap.status == TaskStatus::Running && !active_ids.contains(&snap.task_id) {
                snap.status = TaskStatus::Interrupted;
                snap.cancelling = false;
                snap.ended_at_ms.get_or_insert_with(now_ms);
                snap.error.get_or_insert_with(|| "task interrupted after process restart or crash".into());
                if self.store.put_module_record("durable_task", &snap.task_id, &snap).is_ok() { reconciled += 1; }
            }
        }
        reconciled
    }

    pub fn spawn(self: &Arc<Self>, ctx: &ToolContext, role: String, system_prompt: String, task_prompt: String, background: bool, max_steps: usize) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_full_options(ctx, role, system_prompt, task_prompt, background, max_steps, SubagentSpawnOptions::default())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_options(
        self: &Arc<Self>, ctx: &ToolContext, role: String, system_prompt: String, task_prompt: String,
        background: bool, max_steps: usize, model_override: Option<String>, allowed_tools: Option<Vec<String>>,
    ) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_full_options(ctx, role, system_prompt, task_prompt, background, max_steps,
            SubagentSpawnOptions { model_override, allowed_tools, ..SubagentSpawnOptions::default() })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_full_options(
        self: &Arc<Self>, ctx: &ToolContext, role: String, system_prompt: String, task_prompt: String,
        background: bool, max_steps: usize, options: SubagentSpawnOptions,
    ) -> Result<SubagentTaskSnapshot, String> {
        self.spawn_with_reasoning(ctx, role, system_prompt, task_prompt, background, max_steps, options, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_reasoning(
        self: &Arc<Self>, ctx: &ToolContext, role: String, system_prompt: String, task_prompt: String,
        background: bool, max_steps: usize, options: SubagentSpawnOptions,
        reasoning_effort: Option<&str>, expert_settings: Option<&Value>,
    ) -> Result<SubagentTaskSnapshot, String> {
        let per_parent_cfg = (!ctx.session_id.trim().is_empty()).then(|| self.parent_configs.lock().unwrap().get(&ctx.session_id).cloned()).flatten();
        let (mut route, mut policy, hooks, parent_cancel, approval_callback, tool_factory) = if let Some(cfg) = per_parent_cfg {
            (cfg.route, cfg.policy, cfg.hooks, (!background).then_some(cfg.parent_cancel).flatten(),
                cfg.approval_callback, cfg.tool_factory.or_else(|| self.tool_factory.lock().unwrap().clone()))
        } else {
            let route = self.base_route.lock().unwrap().clone()
                .ok_or_else(|| "parent model route is not configured for subagent spawning".to_string())?;
            let policy = self.base_policy.lock().unwrap().clone().unwrap_or(EffectivePolicy {
                profile: ctx.permission_profile, workspace_trusted: false, network_allowed: ctx.network_allowed,
                rules: Vec::new(), plan_mode: false, read_only: false, domain_ask_patterns: Vec::new(),
            });
            (route, policy, self.base_hooks.lock().unwrap().clone(),
                (!background).then(|| self.parent_cancel.lock().unwrap().clone()).flatten(),
                self.approval_callback.lock().unwrap().clone(), self.tool_factory.lock().unwrap().clone())
        };
        let call_spec = ExecutionTargetSpec {
            execution_backend: options.execution_backend.clone(), model_tier: options.model_tier,
            model: options.model_override.clone(), reasoning_effort: options.reasoning_effort.clone(),
        };
        let has_call_spec = call_spec.execution_backend.is_some() || call_spec.model_tier.is_some()
            || call_spec.model.is_some() || call_spec.reasoning_effort.is_some();
        let resolved_target = crate::expert_executor::resolve_execution_target_for_owner(
            Some(&ctx.session_id), &self.caller, &self.store, &mut route, has_call_spec.then_some(&call_spec), expert_settings,
            expert_settings.and_then(expert_model_override),
            reasoning_effort.or_else(|| expert_settings.and_then(expert_reasoning_effort)),
            &ctx.workspace_root, ctx.network_allowed && policy.network_allowed, expert_settings.is_none(),
        )?;
        let caller = resolved_target.caller;
        let (notify_parent_inboxes, notify_default_inbox) = (Arc::clone(&self.parent_inboxes), Arc::clone(&self.default_parent_inbox));

        struct SlotReservationGuard<'a> { mgr: &'a SubagentManager, active: bool }
        impl Drop for SlotReservationGuard<'_> {
            fn drop(&mut self) { if self.active { self.mgr.reserved_slots.fetch_sub(1, Ordering::SeqCst); } }
        }

        let parent_session_id = (!ctx.session_id.trim().is_empty()).then(|| ctx.session_id.clone());
        let parent_task_id = parent_session_id.as_deref().and_then(|s| s.strip_prefix("sub_")).filter(|id| id.starts_with("task_")).map(ToOwned::to_owned);
        let parent_snap = parent_task_id.as_deref().and_then(|pid| self.read(pid).ok());
        if parent_task_id.is_some() && parent_snap.is_none() {
            return Err("parent subagent task no longer exists; cannot spawn nested subagent".into());
        }
        let mut allowed_tools = options.allowed_tools;
        if let Some(pid) = &parent_task_id {
            let tasks = self.tasks.lock().unwrap();
            let parent = tasks.get(pid).ok_or("parent subagent is no longer active")?;
            if let Some(cap) = parent.allowed_tools.as_ref().filter(|tools| !tools.iter().any(|n| n == "*")) {
                let mut narrowed = cap.clone();
                if let Some(requested) = &allowed_tools {
                    narrowed.retain(|name| requested.iter().any(|n| n == "*" || n == name));
                }
                allowed_tools = Some(narrowed);
            }
        }
        let req_max_depth = if options.max_depth == 0 { DEFAULT_SUBAGENT_MAX_DEPTH } else { options.max_depth }.min(HARD_MAX_SUBAGENT_DEPTH);
        let (child_depth, effective_max_depth) = if let Some(ref ps) = parent_snap {
            let pcap = if ps.max_depth == 0 { DEFAULT_SUBAGENT_MAX_DEPTH } else { ps.max_depth };
            (ps.depth.saturating_add(1), pcap.min(req_max_depth).min(HARD_MAX_SUBAGENT_DEPTH))
        } else { (options.depth, req_max_depth) };
        if child_depth >= effective_max_depth {
            return Err(format!("maximum subagent recursion depth ({effective_max_depth}) reached"));
        }

        let max_concurrent = max_concurrent_subagents();
        let (mut slot_guard, task_id) = {
            let tasks_guard = self.tasks.lock().unwrap();
            let active_count = tasks_guard.values().filter(|e| e.snapshot.lock().unwrap().status == TaskStatus::Running).count();
            if active_count + self.reserved_slots.load(Ordering::SeqCst) >= max_concurrent {
                return Err(format!("maximum {max_concurrent} concurrent subagents reached"));
            }
            self.reserved_slots.fetch_add(1, Ordering::SeqCst);
            let candidate = (0..16).map(|_| format!("task_{}", new_id().replace('-', "").chars().take(12).collect::<String>()))
                .find(|id| !tasks_guard.contains_key(id))
                .unwrap_or_else(|| format!("task_{}", new_id().replace('-', "")));
            (SlotReservationGuard { mgr: self, active: true }, candidate)
        };
        let session_id = format!("sub_{task_id}");

        if !ctx.session_id.trim().is_empty() {
            nola_store::conversation_access::bind_child(&self.store, &session_id, &ctx.session_id)
                .map_err(|e| format!("Could not bind expert conversation: {e}"))?;
        }

        let resolved_cluster_id = if let Some(ref ps) = parent_snap {
            ps.cluster_id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("cluster_{}", ps.task_id))
        } else if let Some(sid) = parent_session_id.as_deref() { format!("cluster_{sid}") }
        else { format!("cluster_{task_id}") };

        let (worktree_path, branch, isolated_workspace, effective_isolation) =
            acquire_task_isolation(&ctx.workspace_root, &task_id, options.worktree, options.isolation.as_deref())?;

        let (cancel, timed_out, inbox) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
        let prompt_summary = {
            let compact = task_prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            (!compact.is_empty()).then(|| {
                let mut t: String = compact.chars().take(140).collect();
                if compact.chars().count() > 140 { t.push('…'); }
                t
            })
        };
        let check_parent_task_id = parent_task_id.clone();
        let initial_snap = SubagentTaskSnapshot {
            task_id: task_id.clone(), role: role.clone(), session_id: session_id.clone(),
            status: TaskStatus::Running, cancelling: false, output: String::new(), error: None, steps: 0,
            started_at_ms: now_ms(), ended_at_ms: None,
            worktree_path: worktree_path.as_ref().map(|p| p.display().to_string()), branch: branch.clone(),
            parent_session_id, parent_task_id, prompt_summary, model: Some(resolved_target.resolved_model.clone()),
            active_tool: None, last_event_summary: Some("Starting".into()),
            cluster_id: Some(resolved_cluster_id.clone()), depth: child_depth, max_depth: effective_max_depth,
            isolation: effective_isolation, execution_backend: Some(resolved_target.execution_backend.clone()),
            resolved_model: Some(resolved_target.resolved_model.clone()), reasoning_effort: resolved_target.reasoning_effort.clone(),
        };
        let live_observer = self.observer.lock().unwrap().clone();
        let entry = Arc::new(SubagentEntry {
            allowed_tools: allowed_tools.clone(),
            snapshot: Mutex::new(initial_snap.clone()), cancel: Arc::clone(&cancel), deleted: Arc::new(AtomicBool::new(false)),
            timed_out: Arc::clone(&timed_out), worktree_cleaned: Arc::new(Once::new()), inbox: Arc::clone(&inbox),
            repo_root: ctx.workspace_root.clone(), worktree_path: worktree_path.clone(), branch, isolated_workspace,
        });
        {
            let mut tasks_guard = self.tasks.lock().unwrap();
            if let Some(ref pid) = check_parent_task_id {
                let ok = tasks_guard.get(pid).is_some_and(|pe| {
                    let ps = pe.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    ps.status == TaskStatus::Running && !ps.cancelling && !pe.cancel.load(Ordering::SeqCst)
                });
                if !ok {
                    drop(tasks_guard);
                    cleanup_worktree_if_terminal(&entry, &TaskStatus::Stopped);
                    return Err("parent subagent task is stopping or no longer running; cannot spawn nested subagent".into());
                }
            }
            tasks_guard.insert(task_id.clone(), Arc::clone(&entry));
            slot_guard.active = false;
            self.reserved_slots.fetch_sub(1, Ordering::SeqCst);
            let mut finished: Vec<(i64, String)> = tasks_guard.iter().filter_map(|(id, e)| {
                let s = e.snapshot.lock().unwrap();
                (s.status != TaskStatus::Running).then_some((s.ended_at_ms.unwrap_or(s.started_at_ms), id.clone()))
            }).collect();
            if finished.len() > MAX_RETAINED_FINISHED_SUBAGENTS {
                finished.sort_by_key(|(ts, _)| *ts);
                let remove_count = finished.len() - MAX_RETAINED_FINISHED_SUBAGENTS;
                for (_, old_id) in finished.into_iter().take(remove_count) {
                    tasks_guard.remove(&old_id);
                }
            }
        }
        let _ = self.store.put_module_record("durable_task", &task_id, &initial_snap);
        self.emit_observer_snapshot(&initial_snap);

        let last_activity = Arc::new(Mutex::new(Instant::now()));
        let timeout_secs = options.timeout_secs.unwrap_or(DEFAULT_SUBAGENT_TIMEOUT_SECS);
        if timeout_secs > 0 {
            let (wd_entry, wd_signal, wd_cancel, wd_timed_out, wd_act) = (
                Arc::clone(&entry), Arc::clone(&self.completion_signal), Arc::clone(&cancel), Arc::clone(&timed_out), Arc::clone(&last_activity),
            );
            thread::spawn(move || {
                let (stall_limit, max_wall) = (Duration::from_secs(timeout_secs), Instant::now() + Duration::from_secs(timeout_secs.saturating_mul(3)));
                let (lock, cvar) = &*wd_signal;
                let mut seq = lock.lock().unwrap();
                loop {
                    if !wd_entry.snapshot.lock().is_ok_and(|s| s.status == TaskStatus::Running) || wd_cancel.load(Ordering::Relaxed) { break; }
                    let now = Instant::now();
                    let next = (*wd_act.lock().unwrap() + stall_limit).min(max_wall);
                    if now >= next { wd_timed_out.store(true, Ordering::SeqCst); wd_cancel.store(true, Ordering::SeqCst); break; }
                    seq = cvar.wait_timeout(seq, next - now).unwrap().0;
                }
            });
        }

        let parent_sid_trimmed = ctx.session_id.trim();
        if !parent_sid_trimmed.is_empty() {
            for meta_key in [format!("conv_meta:{parent_sid_trimmed}"), format!("session_meta:{parent_sid_trimmed}")] {
                if let Ok(Some(meta)) = self.store.get_kv(&meta_key) {
                    if let Some(raw_prof) = meta.get("permissionProfile").or_else(|| meta.get("permission_profile")).and_then(Value::as_str) {
                        if let Ok(p) = nola_types::PermissionProfile::parse_strict(raw_prof) {
                            // Only attenuate (never escalate) relative to the parent's active runtime profile.
                            let rank = |prof: nola_types::PermissionProfile| match prof {
                                nola_types::PermissionProfile::Cautious => 0u8,
                                nola_types::PermissionProfile::WorkspaceAuto => 1u8,
                                nola_types::PermissionProfile::AllowAll => 2u8,
                            };
                            if rank(p) < rank(policy.profile) {
                                policy.profile = p;
                            }
                        }
                        break;
                    }
                }
            }
        }
        let child_ctx = if let Some(ref wt_path) = worktree_path {
            let mut iso = ToolContext::new(wt_path).with_session_id(session_id.clone());
            iso.network_allowed = ctx.network_allowed; iso.interactive_user_input = false;
            iso.permission_profile = policy.profile; iso.sandbox_mode = ctx.sandbox_mode;
            iso
        } else {
            let mut inh = ctx.clone().with_session_id(session_id.clone());
            inh.clear_documents(); inh.interactive_user_input = false; inh.permission_profile = policy.profile;
            inh
        };
        if !parent_sid_trimmed.is_empty() {
            policy.apply_durable_grants(&self.store, parent_sid_trimmed, &child_ctx.workspace_root);
        }
        let allow_nested_spawn = child_depth.saturating_add(1) < effective_max_depth;
        if allow_nested_spawn {
            self.configure_parent_for(&session_id, ParentSessionConfig {
                route: route.clone(), policy: policy.clone(), hooks: hooks.clone(),
                parent_cancel: Some(Arc::clone(&cancel)), approval_callback: approval_callback.clone(), tool_factory: tool_factory.clone(),
            });
            self.set_parent_inbox_for(&session_id, Arc::clone(&inbox));
        }

        let (store, ev_store, persist_store) = (self.store.clone(), self.store.clone(), self.store.clone());
        let (ev_task_id, persist_task_id, child_agent_id, cleanup_task_id) = (task_id.clone(), task_id.clone(), task_id.clone(), task_id.clone());
        let (child_entry, panic_entry) = (Arc::clone(&entry), Arc::clone(&entry));
        let (ev_last_activity, signal_done) = (Arc::clone(&last_activity), Arc::clone(&self.completion_signal));
        let source_delivery_check = *self.source_delivery_check.lock().unwrap();
        let child_atif = self.atif_recorder.lock().unwrap().as_ref().map(|p| {
            p.spawn_subagent(format!("subagent-{task_id}"), session_id.clone(), role.clone(), route.model.clone(), &task_prompt)
        });
        let expert_sets = expert_settings.map(crate::toolsets::expert_toolset_ids).unwrap_or_default();
        let (cluster_bus, cluster_blackboard) = (Arc::clone(&self.cluster_bus), Arc::clone(&self.cluster_blackboard));
        let (child_cluster_id, cleanup_cluster_id) = (resolved_cluster_id.clone(), resolved_cluster_id);
        let (mgr_for_child, mgr_for_cleanup, cleanup_session_id) = (Arc::clone(self), Arc::clone(self), session_id.clone());

        let run_child = move || {
            let done_observer = live_observer.clone();
            let unwind_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let mut reg = tool_factory.as_ref().map_or_else(ToolRegistry::with_builtin_tools, |f| f(&child_ctx.workspace_root));
                let force_tool_set = match &allowed_tools {
                    Some(names) if !names.iter().any(|n| n == "*") => ForceToolSet::All,
                    _ => ForceToolSet::Auto,
                };
                let allow_nested_by_filter = allowed_tools.as_ref().is_none_or(|a| a.iter().any(|x| x == "*" || x == "spawn_agent"));
                crate::toolsets::apply_active_toolsets(&store, &mut reg, &expert_sets);
                register_cluster_tools(cluster_bus, cluster_blackboard, child_cluster_id, child_agent_id, &mut reg);
                if allow_nested_spawn && allow_nested_by_filter {
                    reg.register(Arc::new(SpawnAgentTool { mgr: Arc::clone(&mgr_for_child) }));
                    reg.register(Arc::new(TaskControlTool { mgr: Arc::clone(&mgr_for_child) }));
                }
                if let Some(allow) = allowed_tools {
                    let mut filtered = ToolRegistry::default();
                    for spec in reg.all_specs() {
                        if allow.iter().any(|a| a == "*" || a == &spec.schema.name) {
                            if let Some(h) = reg.get(&spec.schema.name) { filtered.register(h); }
                        }
                    }
                    reg = filtered;
                }
                let mut engine = AgentEngine::new(store, Arc::new(reg), caller);
                if let Some(check) = source_delivery_check { engine = engine.with_source_delivery_check(check); }
                if let Some(rec) = child_atif { engine = engine.with_atif_recorder(rec); }
                if parent_cancel.as_ref().is_some_and(|pc| pc.load(Ordering::Relaxed)) { cancel.store(true, Ordering::SeqCst); }
                let cfg = AgentRunConfig {
                    session_id: Some(session_id), resume: false, route,
                    frozen_system_blocks: vec![FrozenSystemBlock {
                        id: "subagent_role".into(),
                        text: if system_prompt.trim().is_empty() {
                            format!("You are a focused Nola subagent acting as '{role}'. Complete the delegated task thoroughly and return a concise, verified report.")
                        } else { system_prompt },
                    }],
                    host_capabilities: HostCapabilities { interactive_user_input: false, network_allowed: child_ctx.network_allowed },
                    policy, hooks, approval: approval_callback,
                    max_steps: if max_steps == 0 { 24 } else { max_steps },
                    force_tool_set, stream: false, json_schema: None,
                    cancel: Arc::clone(&cancel), auto_recall_memory: false, inbox: Some(inbox),
                };
                let (parent_c, child_c) = (parent_cancel.clone(), Arc::clone(&cancel));
                let mut child_ctx = child_ctx;
                child_ctx.cancel = Some(Arc::clone(&cancel));
                struct ChildSessionResourceGuard {
                    session_id: String,
                    shell: Arc<nola_tools::ShellExecutionPipeline>,
                    pty: Arc<nola_tools::PtyManager>,
                    browser: Arc<nola_tools::BrowserManager>,
                }
                impl Drop for ChildSessionResourceGuard {
                    fn drop(&mut self) {
                        self.shell.close_for_conversation(&self.session_id);
                        self.pty.close_for_conversation(&self.session_id);
                        self.browser.close_for_conversation(&self.session_id);
                    }
                }
                let _child_resource_guard = ChildSessionResourceGuard {
                    session_id: child_ctx.session_id.clone(),
                    shell: Arc::clone(&child_ctx.shell),
                    pty: Arc::clone(&child_ctx.pty),
                    browser: Arc::clone(&child_ctx.browser),
                };
                struct CancelWatcherGuard { state: Arc<(Mutex<bool>, Condvar)> }
                impl Drop for CancelWatcherGuard {
                    fn drop(&mut self) { if let Ok(mut d) = self.state.0.lock() { *d = true; } self.state.1.notify_all(); }
                }
                let _cancel_watcher_guard = parent_cancel.as_ref().map(|pc| {
                    let state = Arc::new((Mutex::new(false), Condvar::new()));
                    let (ws, wp, wc) = (Arc::clone(&state), Arc::clone(pc), Arc::clone(&cancel));
                    thread::spawn(move || {
                        let (lock, cvar) = &*ws;
                        let mut done = lock.lock().unwrap();
                        while !*done && !wc.load(Ordering::Relaxed) {
                            if wp.load(Ordering::Relaxed) { wc.store(true, Ordering::SeqCst); break; }
                            done = cvar.wait_timeout(done, Duration::from_millis(15)).unwrap().0;
                        }
                    });
                    CancelWatcherGuard { state }
                });
                let (ev_entry, ev_observer) = (Arc::clone(&child_entry), live_observer.clone());
                let (mut last_persisted_at, mut last_persisted_tool) = (Instant::now(), None::<String>);
                let touch_activity = || { if let Ok(mut a) = ev_last_activity.lock() { *a = Instant::now(); } };
                let mut persist_if_due = |snap: &SubagentTaskSnapshot| {
                    if snap.status == TaskStatus::Running && (snap.active_tool != last_persisted_tool || last_persisted_at.elapsed() >= Duration::from_millis(500)) {
                        last_persisted_at = Instant::now();
                        last_persisted_tool = snap.active_tool.clone();
                        if !ev_entry.deleted.load(Ordering::SeqCst) { let _ = ev_store.put_module_record("durable_task", &ev_task_id, snap); }
                    }
                };
                let run_res = engine.run(&child_ctx, &task_prompt, cfg, |event| {
                    if parent_c.as_ref().is_some_and(|p| p.load(Ordering::Relaxed)) { child_c.store(true, Ordering::SeqCst); }
                    let mut updated_snap = None;
                    match event {
                        AgentEvent::SessionStarted { model, session_id } => {
                            let _ = ev_store.append_event(&session_id, "user_message", json!({"id": format!("{session_id}:assignment"), "content": task_prompt}), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE);
                            touch_activity();
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                if !model.is_empty() { snap.model = Some(model.clone()); snap.resolved_model = Some(model); }
                                snap.last_event_summary = Some("Thinking".into());
                                updated_snap = Some(snap.clone());
                            }
                        }
                        AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } => touch_activity(),
                        AgentEvent::ToolStarted { name, .. } => {
                            touch_activity();
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                snap.steps = snap.steps.saturating_add(1);
                                snap.active_tool = Some(name.clone());
                                snap.last_event_summary = Some(format!("Running {name}"));
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref s) = updated_snap { persist_if_due(s); }
                        }
                        AgentEvent::ToolFinished { name, is_error, summary, .. } => {
                            touch_activity();
                            if let Ok(mut snap) = ev_entry.snapshot.lock() {
                                snap.active_tool = None;
                                let brief: String = summary.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(72).collect();
                                let mark = if is_error { "✗" } else { "✓" };
                                snap.last_event_summary = Some(if brief.is_empty() { format!("{mark} {name}") } else { format!("{mark} {name}: {brief}") });
                                updated_snap = Some(snap.clone());
                            }
                            if let Some(ref s) = updated_snap { persist_if_due(s); }
                        }
                        _ => {}
                    }
                    if let (Some(obs), Some(snap)) = (ev_observer.as_ref(), updated_snap) { obs(snap); }
                });
                let mut snap = child_entry.snapshot.lock().unwrap().clone();
                snap.active_tool = None;
                snap.cancelling = false;
                let (res_cancelled, res_err) = match run_res {
                    Ok(res) => { snap.output = res.final_text; snap.steps = res.steps.max(snap.steps); (res.cancelled, res.stop_reason) }
                    Err(e) => (false, Some(e.to_string())),
                };
                if timed_out.load(Ordering::SeqCst) {
                    snap.status = TaskStatus::Failed;
                    snap.error = Some(format!("subagent exceeded stall watchdog timeout ({timeout_secs}s)"));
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
                    let panic_msg = payload.downcast_ref::<&str>().map(|s| (*s).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "subagent task panicked".to_string());
                    let mut snap = panic_entry.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    snap.cancelling = false; snap.active_tool = None; snap.status = TaskStatus::Failed;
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
                    let notice = json!({
                        "type": "subagent_completed", "task_id": completed_snap.task_id, "role": completed_snap.role,
                        "status": completed_snap.status, "steps": completed_snap.steps,
                        "worktree_path": completed_snap.worktree_path, "branch": completed_snap.branch,
                        "output_preview": completed_snap.output.chars().take(400).collect::<String>(),
                        "error": completed_snap.error,
                    });
                    if let Ok(mut q) = p_inbox.lock() {
                        q.push(format!("<subagent_notification>\n{}\n</subagent_notification>", serde_json::to_string(&notice).unwrap_or_default()));
                    }
                }
            }

            {
                let mut guard = panic_entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                *guard = completed_snap.clone();
                if !panic_entry.deleted.load(Ordering::SeqCst) {
                    let _ = persist_store.put_module_record("durable_task", &persist_task_id, &*guard);
                }
            }
            if allow_nested_spawn { mgr_for_cleanup.clear_parent_for(&cleanup_session_id); }
            let _ = mgr_for_cleanup.cluster_blackboard.release_all_for_owner(&cleanup_cluster_id, &cleanup_task_id);
            cleanup_worktree_if_terminal(&panic_entry, &completed_snap.status);
            if let Some(ref obs) = done_observer { obs(completed_snap); }
            notify_completion_signal(&signal_done);
        };

        if background { thread::spawn(run_child); } else { run_child(); }
        let snap = entry.snapshot.lock().unwrap().clone();
        Ok(snap)
    }

    pub fn list(&self) -> Vec<SubagentTaskSnapshot> {
        let mut by_id: BTreeMap<String, SubagentTaskSnapshot> = self.store.list_module_records::<SubagentTaskSnapshot>("durable_task")
            .unwrap_or_default().into_iter().map(|s| (s.task_id.clone(), s)).collect();
        for (id, entry) in self.tasks.lock().unwrap().iter() { by_id.insert(id.clone(), entry.snapshot.lock().unwrap().clone()); }
        let mut items: Vec<_> = by_id.into_values().collect();
        items.sort_by(|a, b| a.started_at_ms.cmp(&b.started_at_ms).then_with(|| a.task_id.cmp(&b.task_id)));
        items
    }

    fn collect_subtree_tasks_and_sessions(&self, parent_session_id: &str) -> (HashSet<String>, Vec<SubagentTaskSnapshot>) {
        let mem_snaps: Vec<_> = self.tasks.lock().unwrap_or_else(|e| e.into_inner()).values()
            .map(|e| e.snapshot.lock().unwrap_or_else(|p| p.into_inner()).clone()).collect();
        let mut visited_sessions = HashSet::from([parent_session_id.to_string()]);
        let (mut frontier, mut by_id) = (vec![parent_session_id.to_string()], BTreeMap::new());
        while !frontier.is_empty() && visited_sessions.len() < 10_000 {
            let owner_refs: Vec<&str> = frontier.iter().map(String::as_str).collect();
            let frontier_set: HashSet<&str> = owner_refs.iter().copied().collect();
            let db_children = self.store.list_module_records_matching::<SubagentTaskSnapshot>("durable_task", "$.parent_session_id", &owner_refs).unwrap_or_default();
            let mut next = Vec::new();
            for snap in db_children.into_iter().chain(mem_snaps.iter().filter(|s| s.parent_session_id.as_deref().is_some_and(|p| frontier_set.contains(p))).cloned()) {
                if !snap.session_id.is_empty() && visited_sessions.insert(snap.session_id.clone()) { next.push(snap.session_id.clone()); }
                by_id.insert(snap.task_id.clone(), snap);
            }
            frontier = next;
        }
        let mut items: Vec<_> = by_id.into_values().collect();
        items.sort_by(|a, b| a.started_at_ms.cmp(&b.started_at_ms).then_with(|| a.task_id.cmp(&b.task_id)));
        (visited_sessions, items)
    }

    pub fn list_for_parent(&self, parent_session_id: &str) -> Vec<SubagentTaskSnapshot> {
        self.collect_subtree_tasks_and_sessions(parent_session_id).1
    }

    pub fn is_ancestor_or_owner(&self, caller_session: &str, target: &SubagentTaskSnapshot) -> bool {
        if target.parent_session_id.as_deref() == Some(caller_session) { return true; }
        let (mut cursor_parent, mut visited) = (target.parent_session_id.clone(), HashSet::new());
        for _ in 0..8 {
            let Some(psid) = cursor_parent.take() else { break; };
            if psid == caller_session { return true; }
            if !visited.insert(psid.clone()) { break; }
            let Some(ptask_id) = psid.strip_prefix("sub_") else { break; };
            if let Ok(psnap) = self.read(ptask_id) {
                if psnap.parent_session_id.as_deref() == Some(caller_session) { return true; }
                cursor_parent = psnap.parent_session_id;
            }
        }
        !caller_session.starts_with("sub_") && target.cluster_id.as_deref() == Some(format!("cluster_{caller_session}").as_str())
    }

    pub fn read(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        if let Some(snap) = self.tasks.lock().unwrap().get(task_id).map(|e| e.snapshot.lock().unwrap().clone()) {
            return Ok(snap);
        }
        self.store.get_module_record::<SubagentTaskSnapshot>("durable_task", task_id).ok().flatten()
            .ok_or_else(|| format!("unknown task '{task_id}'"))
    }

    pub fn wait(&self, task_id: &str, timeout_ms: u64) -> Result<SubagentTaskSnapshot, String> {
        self.wait_cancellable(task_id, timeout_ms, None)
    }

    pub fn wait_cancellable(&self, task_id: &str, timeout_ms: u64, cancel: Option<&AtomicBool>) -> Result<SubagentTaskSnapshot, String> {
        self.wait_many_cancellable(&[task_id.to_string()], WaitMode::All, timeout_ms, cancel)?
            .into_iter().next().ok_or_else(|| format!("unknown task '{task_id}'"))
    }

    pub fn wait_many(&self, task_ids: &[String], wait_mode: WaitMode, timeout_ms: u64) -> Result<Vec<SubagentTaskSnapshot>, String> {
        self.wait_many_cancellable(task_ids, wait_mode, timeout_ms, None)
    }

    pub fn wait_many_cancellable(&self, task_ids: &[String], wait_mode: WaitMode, timeout_ms: u64, cancel: Option<&AtomicBool>) -> Result<Vec<SubagentTaskSnapshot>, String> {
        if task_ids.is_empty() { return Err("wait requires at least one task_id".into()); }
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) { return Err("wait cancelled".into()); }
        let entries: Vec<Option<Arc<SubagentEntry>>> = {
            let map = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            task_ids.iter().map(|id| map.get(id).cloned()).collect()
        };
        for (id, entry) in task_ids.iter().zip(entries.iter()) {
            if entry.is_none() && self.store.get_module_record::<SubagentTaskSnapshot>("durable_task", id).ok().flatten().is_none() {
                return Err(format!("unknown task '{id}'"));
            }
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(50, 300_000));
        let (lock, cvar) = &*self.completion_signal;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) { return Err("wait cancelled".into()); }
            let observed_seq = *lock.lock().unwrap_or_else(|e| e.into_inner());
            let snapshots: Vec<SubagentTaskSnapshot> = task_ids.iter().zip(entries.iter()).map(|(id, entry)| match entry {
                Some(e) => e.snapshot.lock().unwrap_or_else(|p| p.into_inner()).clone(),
                None => {
                    let mut snap = self.store.get_module_record::<SubagentTaskSnapshot>("durable_task", id).ok().flatten()
                        .unwrap_or_else(|| missing_task_snapshot(id));
                    if snap.status == TaskStatus::Running {
                        snap.status = TaskStatus::Interrupted; snap.cancelling = false; snap.ended_at_ms = Some(now_ms());
                        snap.error.get_or_insert_with(|| "background task is no longer running in this runtime".into());
                        let _ = self.store.put_module_record("durable_task", id, &snap);
                    }
                    snap
                }
            }).collect();
            let done = match wait_mode {
                WaitMode::All => snapshots.iter().all(|s| s.status != TaskStatus::Running),
                WaitMode::Any => snapshots.iter().any(|s| s.status != TaskStatus::Running),
            };
            let now = Instant::now();
            if done || now >= deadline { return Ok(snapshots); }
            let wait_slice = (deadline - now).min(Duration::from_millis(if cancel.is_some() { 50 } else { 200 }));
            let seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *seq == observed_seq { let _ = cvar.wait_timeout(seq, wait_slice).unwrap_or_else(|e| e.into_inner()); }
        }
    }

    fn mark_entry_cancelling(&self, task_id: &str, entry: &SubagentEntry) -> Option<SubagentTaskSnapshot> {
        entry.cancel.store(true, Ordering::SeqCst);
        let mut snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        if snap.status == TaskStatus::Running && snap.ended_at_ms.is_none() {
            snap.cancelling = true;
            snap.last_event_summary = Some("Stopping…".into());
            if !entry.deleted.load(Ordering::SeqCst) { let _ = self.store.put_module_record("durable_task", task_id, &*snap); }
            Some(snap.clone())
        } else { None }
    }

    fn wait_entries_stopped(&self, entries: &[&Arc<SubagentEntry>], max_wait: Duration) {
        let deadline = Instant::now() + max_wait;
        let (lock, cvar) = &*self.completion_signal;
        let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let all_stopped = entries.iter().all(|e| {
                let s = e.snapshot.lock().unwrap_or_else(|p| p.into_inner());
                s.ended_at_ms.is_some() || s.status != TaskStatus::Running
            });
            let now = Instant::now();
            if all_stopped || now >= deadline { break; }
            seq = cvar.wait_timeout(seq, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub fn stop(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        let entry = self.tasks.lock().unwrap().get(task_id).cloned().ok_or_else(|| format!("unknown task '{task_id}'"))?;
        let cancelling_snap = self.mark_entry_cancelling(task_id, &entry);
        self.notify_completion();
        if let Some(ref snap) = cancelling_snap { self.emit_observer_snapshot(snap); }
        let _ = self.stop_all_for_parent(&format!("sub_{task_id}"));
        self.wait_entries_stopped(&[&entry], Duration::from_millis(300));
        let snap = entry.snapshot.lock().unwrap().clone();
        cleanup_worktree_if_terminal(&entry, &snap.status);
        let _ = entry.timed_out.load(Ordering::Relaxed);
        Ok(snap)
    }

    pub fn stop_or_mark_cancelled(&self, task_id: &str) -> Result<SubagentTaskSnapshot, String> {
        if self.tasks.lock().unwrap().contains_key(task_id) { return self.stop(task_id); }
        let mut snap = self.store.get_module_record::<SubagentTaskSnapshot>("durable_task", task_id).ok().flatten()
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if snap.status == TaskStatus::Running {
            mark_snapshot_stopped(&mut snap);
            let _ = self.store.put_module_record("durable_task", task_id, &snap);
            self.emit_observer_snapshot(&snap);
        }
        Ok(snap)
    }

    pub fn stop_all_for_parent(&self, parent_session_id: &str) -> usize {
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent_session_id);
        for sid in &subtree_sessions { self.clear_parent_for(sid); }
        let running_entries: Vec<(String, Arc<SubagentEntry>)> = self.tasks.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter_map(|(id, entry)| {
                let s = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                (s.parent_session_id.as_deref().is_some_and(|p| subtree_sessions.contains(p)) && s.status == TaskStatus::Running)
                    .then_some((id.clone(), Arc::clone(entry)))
            }).collect();
        if !running_entries.is_empty() {
            let observer_snaps: Vec<_> = running_entries.iter().filter_map(|(id, e)| self.mark_entry_cancelling(id, e)).collect();
            self.notify_completion();
            for snap in &observer_snaps { self.emit_observer_snapshot(snap); }
            let refs: Vec<&Arc<SubagentEntry>> = running_entries.iter().map(|(_, e)| e).collect();
            self.wait_entries_stopped(&refs, Duration::from_millis(500));
        }
        let mut stopped_ids = HashSet::new();
        for (task_id, entry) in &running_entries {
            let status = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner()).status.clone();
            cleanup_worktree_if_terminal(entry, &status);
            stopped_ids.insert(task_id.clone());
        }
        let owner_refs: Vec<&str> = subtree_sessions.iter().map(String::as_str).collect();
        for mut snap in self.store.list_module_records_matching::<SubagentTaskSnapshot>("durable_task", "$.parent_session_id", &owner_refs).unwrap_or_default() {
            if snap.status == TaskStatus::Running && !stopped_ids.contains(&snap.task_id) {
                mark_snapshot_stopped(&mut snap);
                if self.store.put_module_record("durable_task", &snap.task_id, &snap).is_ok() {
                    self.emit_observer_snapshot(&snap);
                    stopped_ids.insert(snap.task_id.clone());
                }
            }
        }
        stopped_ids.len()
    }

    pub fn forget_deleted_parent(&self, parent: &str) {
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent);
        for sid in &subtree_sessions { self.clear_parent_for(sid); }
        self.tasks.lock().unwrap().retain(|_, entry| {
            let owned = entry.snapshot.lock().unwrap().parent_session_id.as_deref().is_some_and(|p| subtree_sessions.contains(p));
            if owned { entry.deleted.store(true, Ordering::SeqCst); entry.cancel.store(true, Ordering::SeqCst); }
            !owned
        });
        self.notify_completion();
        if !parent.starts_with("sub_") {
            let cid = format!("cluster_{parent}");
            self.cluster_bus.cleanup_cluster(&cid);
            self.cluster_blackboard.cleanup_cluster(&cid);
        }
    }

    pub fn cleanup_parent_session(&self, parent_session_id: &str) -> usize {
        let (subtree_sessions, _) = self.collect_subtree_tasks_and_sessions(parent_session_id);
        for entry in self.tasks.lock().unwrap().values() {
            if entry.snapshot.lock().unwrap().parent_session_id.as_deref().is_some_and(|p| subtree_sessions.contains(p)) {
                entry.deleted.store(true, Ordering::SeqCst);
                entry.cancel.store(true, Ordering::SeqCst);
            }
        }
        let _ = self.stop_all_for_parent(parent_session_id);
        let mut to_remove: HashMap<String, String> = HashMap::new();
        {
            let mut guard = self.tasks.lock().unwrap();
            let matching: Vec<(String, String)> = guard.iter().filter_map(|(id, entry)| {
                let s = entry.snapshot.lock().unwrap();
                let owned = s.parent_session_id.as_deref().is_some_and(|p| subtree_sessions.contains(p));
                if owned { entry.deleted.store(true, Ordering::SeqCst); entry.cancel.store(true, Ordering::SeqCst); }
                owned.then_some((id.clone(), s.session_id.clone()))
            }).collect();
            for (tid, csid) in matching { guard.remove(&tid); to_remove.insert(tid, csid); }
        }
        let owner_refs: Vec<&str> = subtree_sessions.iter().map(String::as_str).collect();
        for snap in self.store.list_module_records_matching::<SubagentTaskSnapshot>("durable_task", "$.parent_session_id", &owner_refs).unwrap_or_default() {
            to_remove.entry(snap.task_id).or_insert(snap.session_id);
        }
        let removed_count = to_remove.len();
        for (task_id, child_sid) in to_remove {
            let _ = self.store.delete_module_record("durable_task", &task_id);
            if child_sid.starts_with("sub_") { let _ = self.store.delete_session(&child_sid); }
        }
        if !parent_session_id.starts_with("sub_") {
            let cid = format!("cluster_{parent_session_id}");
            self.cluster_bus.cleanup_cluster(&cid);
            self.cluster_blackboard.cleanup_cluster(&cid);
        }
        removed_count
    }

    pub fn send_message(&self, task_id: &str, message: String) -> Result<usize, String> {
        let entry = self.tasks.lock().unwrap().get(task_id).cloned().ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if entry.snapshot.lock().unwrap().status != TaskStatus::Running { return Err("task is no longer running".into()); }
        let mut inbox = entry.inbox.lock().unwrap();
        inbox.push(message);
        Ok(inbox.len())
    }
}

fn missing_task_snapshot(id: &str) -> SubagentTaskSnapshot {
    SubagentTaskSnapshot {
        task_id: id.to_string(), role: String::new(), session_id: String::new(), status: TaskStatus::Interrupted,
        cancelling: false, output: String::new(), error: Some("task record missing".into()), steps: 0,
        started_at_ms: 0, ended_at_ms: Some(now_ms()), worktree_path: None, branch: None,
        parent_session_id: None, parent_task_id: None, prompt_summary: None, model: None, active_tool: None,
        last_event_summary: None, cluster_id: None, depth: 0, max_depth: DEFAULT_SUBAGENT_MAX_DEPTH,
        isolation: None, execution_backend: None, resolved_model: None, reasoning_effort: None,
    }
}

fn notify_completion_signal(signal: &(Mutex<u64>, Condvar)) {
    let mut seq = signal.0.lock().unwrap();
    *seq = seq.wrapping_add(1);
    signal.1.notify_all();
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
        let cur_dir = if rel_dir.as_os_str().is_empty() { base_root.to_path_buf() } else { base_root.join(&rel_dir) };
        let Ok(entries) = std::fs::read_dir(&cur_dir) else { continue; };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if matches!(name.to_str(), Some(".git" | ".nola" | ".nola-worktrees" | "target" | "node_modules")) { continue; }
            let rel_path = if rel_dir.as_os_str().is_empty() { PathBuf::from(&name) } else { rel_dir.join(&name) };
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue; };
            if meta.file_type().is_dir() {
                if !work_path.join(&rel_path).exists() { return true; }
                stack.push(rel_path);
            } else if meta.file_type().is_file() && std::fs::symlink_metadata(work_path.join(&rel_path)).is_err() {
                return true;
            }
        }
    }
    false
}

fn cleanup_worktree_if_terminal(entry: &SubagentEntry, status: &TaskStatus) {
    if !matches!(status, TaskStatus::Stopped | TaskStatus::Completed | TaskStatus::Failed) { return; }
    if let Some(ref iso) = entry.isolated_workspace {
        entry.worktree_cleaned.call_once(|| {
            if iso.work_path.exists() && iso.collect_modified_files().is_ok_and(|f| f.is_empty()) && !has_deleted_files_in_sandbox(&iso.base_root, &iso.work_path) {
                let _ = release_isolated_workspace(iso);
            }
        });
    } else if let (Some(ref wt), Some(ref br)) = (&entry.worktree_path, &entry.branch) {
        entry.worktree_cleaned.call_once(|| {
            if wt.exists() && is_worktree_unmodified(&entry.repo_root, wt, br) { let _ = remove_task_worktree(&entry.repo_root, wt, br); }
        });
    }
}

fn isolation_backend_label(backend: IsolationBackend) -> &'static str {
    match backend { IsolationBackend::LayerFs => "layerfs", IsolationBackend::CowReflink => "cow", IsolationBackend::GitWorktree => "worktree" }
}

type TaskIsolation = (Option<PathBuf>, Option<String>, Option<IsolatedWorkspace>, Option<String>);

fn acquire_iso_workspace(workspace_root: &Path, task_id: &str, backend: Option<IsolationBackend>) -> Result<TaskIsolation, String> {
    let iso = acquire_isolated_workspace(workspace_root, task_id, backend)?;
    let (path, label) = (iso.work_path.clone(), isolation_backend_label(iso.backend).to_string());
    Ok((Some(path), None, Some(iso), Some(label)))
}

fn acquire_task_isolation(workspace_root: &Path, task_id: &str, worktree: bool, isolation_opt: Option<&str>) -> Result<TaskIsolation, String> {
    let iso_req = isolation_opt.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
    match iso_req.as_deref() {
        Some("cow" | "reflink" | "cow_reflink") => acquire_iso_workspace(workspace_root, task_id, Some(IsolationBackend::CowReflink)),
        Some("layerfs" | "layer_fs") => acquire_iso_workspace(workspace_root, task_id, Some(IsolationBackend::LayerFs)),
        Some("worktree" | "git_worktree" | "git") => {
            if !is_git_repo(workspace_root) { return Err("git worktree isolation requested on a non-Git workspace".into()); }
            let (wt, br) = create_task_worktree(workspace_root, task_id)?;
            Ok((Some(wt), Some(br), None, Some("worktree".into())))
        }
        Some("auto") => {
            if is_git_repo(workspace_root) {
                let (wt, br) = create_task_worktree(workspace_root, task_id)?;
                Ok((Some(wt), Some(br), None, Some("worktree".into())))
            } else { acquire_iso_workspace(workspace_root, task_id, None) }
        }
        Some(other) => Err(format!("unsupported isolation mode '{other}' (expected auto, worktree, cow, or layerfs)")),
        None if worktree => {
            if is_git_repo(workspace_root) {
                let (wt, br) = create_task_worktree(workspace_root, task_id)?;
                Ok((Some(wt), Some(br), None, Some("worktree".into())))
            } else { acquire_iso_workspace(workspace_root, task_id, None) }
        }
        None => Ok((None, None, None, None)),
    }
}

fn run_git_stdout(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    nola_tools::hide_console_window(&mut cmd);
    let out = cmd.current_dir(dir).args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) }
    else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

fn is_git_repo(workspace_root: &Path) -> bool {
    run_git_stdout(workspace_root, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s.trim() == "true")
}

fn create_task_worktree(workspace_root: &Path, task_id: &str) -> Result<(PathBuf, String), String> {
    let lock = repo_git_lock(workspace_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let wt_parent = workspace_root.join(".nola").join("worktrees");
    std::fs::create_dir_all(&wt_parent).map_err(|e| format!("failed to create worktree parent dir: {e}"))?;
    let (wt_path, branch) = (wt_parent.join(task_id), format!("nola-task-{task_id}"));
    let wt_str = wt_path.to_string_lossy().into_owned();
    run_git_stdout(workspace_root, &["worktree", "add", "-b", &branch, "--", &wt_str]).map_err(|e| format!("git worktree add failed: {e}"))?;
    Ok((nola_tools::canonicalize_clean(&wt_path).unwrap_or(wt_path), branch))
}

fn is_worktree_unmodified(repo_root: &Path, wt_path: &Path, branch: &str) -> bool {
    run_git_stdout(wt_path, &["status", "--porcelain"]).is_ok_and(|s| s.trim().is_empty())
        && run_git_stdout(repo_root, &["rev-list", "--count", &format!("HEAD..{branch}")]).is_ok_and(|s| s.trim().parse::<u64>().unwrap_or(1) == 0)
}

fn remove_task_worktree(repo_root: &Path, wt_path: &Path, branch: &str) -> Result<(), String> {
    let lock = repo_git_lock(repo_root);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    run_git_stdout(repo_root, &["worktree", "remove", "--", &wt_path.to_string_lossy()])?;
    run_git_stdout(repo_root, &["branch", "-d", branch])?;
    Ok(())
}

fn first_str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
}

fn format_spawn_outcome(snap: &SubagentTaskSnapshot, err_code: &str, subject: &str, default_fail_detail: &str) -> ToolExecutionResult {
    let payload = serde_json::to_value(snap).unwrap_or(json!({}));
    if matches!(snap.status, TaskStatus::Failed | TaskStatus::Stopped) {
        let detail = snap.error.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(default_fail_detail);
        ToolExecutionResult::err_structured(err_code, format!("{subject} -> {:?}: {detail}", snap.status), Some(payload))
    } else {
        let trimmed = snap.output.trim();
        let preview = if trimmed.is_empty() { String::new() } else { format!(" — {}", trimmed.chars().take(240).collect::<String>()) };
        ToolExecutionResult::ok_structured(payload, format!("{subject} -> {:?}{preview}", snap.status))
    }
}

pub fn register_subagent_tools(mgr: &Arc<SubagentManager>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(SpawnAgentTool { mgr: Arc::clone(mgr) }));
    registry.register(Arc::new(ListExpertsTool { mgr: Arc::clone(mgr) }));
    registry.register(Arc::new(ListExecutionTargetsTool::new(mgr.store.clone())));
    registry.register(Arc::new(DelegateExpertTool { mgr: Arc::clone(mgr) }));
    registry.register(Arc::new(TaskControlTool { mgr: Arc::clone(mgr) }));
}

pub fn is_active_expert_record(v: &Value) -> bool {
    v.get("availability").and_then(Value::as_str).is_none_or(|a| !a.eq_ignore_ascii_case("disabled") && !a.eq_ignore_ascii_case("archived"))
}

pub fn is_callable_expert_record(v: &Value) -> bool {
    is_active_expert_record(v) && v.pointer("/defaults/subagentCallable").or_else(|| v.get("subagent_callable")).and_then(Value::as_bool).unwrap_or(true)
}

fn resolve_effective_expert_prompt(expert: &ExpertPeer, raw: &Value) -> String {
    if !expert.system_prompt.trim().is_empty() { return expert.system_prompt.clone(); }
    if let Some(dp) = raw.pointer("/defaults/systemPrompt").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return dp.to_string();
    }
    let desc = raw.get("description").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if !desc.is_empty() {
        format!("You are the saved Nola expert persona '{}' (role: {}).\nResponsibilities & persona:\n{desc}\nRespond directly in this expert's voice and area of expertise.", expert.name, expert.role)
    } else {
        format!("You are the saved Nola expert persona '{}' (role: {}).\nRespond directly, helpfully, and authentically from the perspective and expertise of '{}'.", expert.name, expert.role, expert.name)
    }
}

fn resolve_effective_expert_tools(expert: &ExpertPeer, raw: &Value) -> Option<Vec<String>> {
    if !expert.allowed_tools.is_empty() { return Some(expert.allowed_tools.clone()); }
    let list: Vec<String> = raw.pointer("/defaults/allowedTools").and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|i| i.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect())
        .unwrap_or_default();
    (!list.is_empty()).then_some(list)
}

pub fn expert_model_override(raw: &Value) -> Option<&str> {
    [raw.get("model_override"), raw.pointer("/defaults/modelSelectionID")].into_iter().flatten()
        .filter_map(Value::as_str).map(str::trim).find(|v| !v.is_empty())
}

/// The levels an agent may ask for when it delegates work.
pub fn parse_reasoning_effort(raw: &str) -> Result<String, String> {
    let level = raw.trim().to_ascii_lowercase();
    match level.as_str() {
        "low" | "medium" | "high" | "max" => Ok(level),
        _ => Err(format!("invalid reasoning_effort '{raw}'; expected one of: low, medium, high, max")),
    }
}

fn parse_reasoning_effort_arg(args: &Value) -> Result<Option<String>, ToolExecutionResult> {
    first_str_arg(args, &["reasoning_effort"]).map(parse_reasoning_effort).transpose()
        .map_err(|message| ToolExecutionResult::err_structured("invalid_param", message, None))
}

pub fn expert_reasoning_effort(raw: &Value) -> Option<&str> {
    nola_llm::normalized_wire_reasoning_effort(raw.pointer("/defaults/expertReasoningEffort").and_then(Value::as_str))
}

pub fn lookup_expert_backend(store: &Store, expert_ref: &str) -> Option<String> {
    let norm = expert_ref.trim().trim_start_matches('@');
    if norm.is_empty() { return None; }
    let non_nola = |raw: &Value| {
        let b = crate::expert_executor::read_expert_backend(raw);
        let t = b.trim();
        (!t.is_empty() && !t.eq_ignore_ascii_case("nola")).then(|| t.to_string())
    };
    if let Ok(Some(exact)) = store.get_module_record::<Value>("expert_peer", norm) { return non_nola(&exact); }
    store.list_module_records::<Value>("expert_peer").ok()?.iter().filter(|r| {
        r.get("id").and_then(Value::as_str).is_some_and(|id| id.eq_ignore_ascii_case(norm))
            || r.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(norm))
    }).find_map(non_nola)
}

pub fn find_callable_expert(store: &Store, target: &str) -> Result<Option<(ExpertPeer, Value)>, String> {
    let norm = target.trim().trim_start_matches('@');
    if norm.is_empty() { return Ok(None); }
    let raw = if let Some(exact) = store.get_module_record::<Value>("expert_peer", norm).map_err(|e| e.to_string())? {
        exact
    } else {
        let mut matches = store.list_module_records::<Value>("expert_peer").map_err(|e| e.to_string())?.into_iter()
            .filter(|r| r["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(norm)));
        let Some(first) = matches.next() else { return Ok(None); };
        if matches.next().is_some() { return Err(format!("Multiple experts match '{norm}'. Use an expert ID from list_experts.")); }
        first
    };
    if !is_callable_expert_record(&raw) {
        let ename = raw.get("name").and_then(Value::as_str).unwrap_or(norm);
        return Err(format!("expert '{ename}' is archived, disabled, or opted out of subagent delegation"));
    }
    let expert = serde_json::from_value::<ExpertPeer>(raw.clone()).map_err(|_| format!("expert peer '{norm}' record is malformed"))?;
    Ok(Some((expert, raw)))
}

struct SpawnAgentTool { mgr: Arc<SubagentManager> }

impl ToolHandler for SpawnAgentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "spawn_agent".into(),
                description: "Spawn a local subagent (foreground or background=true) to execute an independent subtask, optionally targeting a saved Expert persona (inheriting its editable prompt, tool suite, and model) or running inside an isolated git worktree. When launching multiple subagents in parallel, set background=true on each call and then collect results with task_control(action='wait').".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "expert": {"type": "string", "description": "Optional saved Expert name or ID to invoke directly as this subagent (inherits its system prompt, tool suite, and model)"},
                        "role": {"type": "string", "description": "Subagent role (e.g. 'Code Researcher', 'Test Fixer'); optional when 'expert' is provided"},
                        "prompt": {"type": "string", "description": "Actionable task instructions"},
                        "system_prompt": {"type": "string", "description": "Optional custom system instructions (overrides saved expert prompt if provided)"},
                        "allowed_tools": {"type": "array", "items": {"type": "string"}, "description": "Optional allowlist to narrow the saved expert tool suite. Omit or pass an empty list to inherit the configured suite."},
                        "background": {"type": "boolean", "description": "Run asynchronously (default false)"},
                        "max_steps": {"type": "integer", "description": "Step cap (default 24)"},
                        "worktree": {"type": "boolean", "description": "Isolate execution in a dedicated git worktree or CoW sandbox (default false)"},
                        "isolation": {"type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Optional workspace isolation backend: auto, worktree, cow (APFS/Btrfs reflink), or layerfs"},
                        "cluster_id": {"type": "string", "description": "Optional cluster ID to group peer agents on the shared ClusterBus and ClusterBlackboard"},
                        "max_depth": {"type": "integer", "minimum": 1, "maximum": 3, "description": "Maximum recursion depth for nested superagent spawning (default 2, max 3)"},
                        "timeout_secs": {"type": "integer", "description": "Watchdog timeout in seconds (default 600)"},
                        "execution_backend": {
                            "type": "string",
                            "enum": std::iter::once("inherit")
                                .chain(std::iter::once("nola"))
                                .chain(nola_types::SUPPORTED_EXTERNAL_AGENTS.iter().map(|s| s.canonical_id))
                                .collect::<Vec<_>>(),
                            "description": "Execution backend. Defaults to inherit (parent/expert). Explicit external backends are strictly isolated and never fall back to Nola."
                        },
                        "model": {"type": "string", "description": "Optional explicit model ID, connection:model, profile ID, or external agent model override."},
                        "model_tier": {"type": "string", "enum": ["inherit", "fast", "balanced", "strong"], "description": "Semantic model tier for Nola subagents (use fast for high-volume read-only fan-out, strong for complex planning/review)."},
                        "reasoning_effort": {"type": "string", "enum": ["low", "medium", "high", "max"], "description": "Optional reasoning effort override for the subagent."}
                    },
                    "required": ["prompt"]
                }),
            },
            tier: ToolTier::Deferred, domain: CapabilityDomain::System, read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let (explicit_expert, role_arg) = (first_str_arg(&args, &["expert", "expert_id", "expert_name"]), first_str_arg(&args, &["role", "name", "agent"]));
        let Some(prompt) = first_str_arg(&args, &["prompt", "task", "instructions", "message"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let execution_backend = match first_str_arg(&args, &["execution_backend"]) {
            Some(r) if r.eq_ignore_ascii_case("inherit") => Some("inherit".into()),
            Some(r) if r.eq_ignore_ascii_case("nola") => Some("nola".into()),
            Some(r) => match nola_types::ExternalAgentId::parse(r) {
                Some(ext) => Some(ext.as_str().to_string()),
                None => {
                    let allowed = std::iter::once("inherit")
                        .chain(std::iter::once("nola"))
                        .chain(nola_types::SUPPORTED_EXTERNAL_AGENTS.iter().map(|s| s.canonical_id))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return ToolExecutionResult::err_structured("invalid_param", format!("unsupported execution_backend '{r}'; expected one of: {allowed}"), None);
                }
            },
            None => None,
        };
        let model_tier = match first_str_arg(&args, &["model_tier"]) {
            Some(r) => match ModelTier::parse_strict(r) { Ok(t) => Some(t), Err(e) => return ToolExecutionResult::err_structured("invalid_param", e, None) },
            None => None,
        };
        let explicit_effort = match parse_reasoning_effort_arg(&args) { Ok(v) => v, Err(e) => return e };
        let explicit_sys = first_str_arg(&args, &["system_prompt"]).map(ToString::to_string);
        let explicit_tools: Option<Vec<String>> = args.get("allowed_tools").and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|i| i.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect::<Vec<_>>())
            .filter(|l| !l.is_empty());

        let resolved_expert = if let Some(target) = explicit_expert {
            match find_callable_expert(&self.mgr.store, target) {
                Ok(Some(pair)) => Some(pair),
                Ok(None) => return ToolExecutionResult::err_structured("expert_not_found", format!("expert '{target}' not found"), None),
                Err(msg) => return ToolExecutionResult::err_structured("expert_unavailable", msg, None),
            }
        } else if let Some(rn) = role_arg {
            match find_callable_expert(&self.mgr.store, rn) {
                Ok(e) => e,
                Err(msg) => return ToolExecutionResult::err_structured("expert_unavailable", msg, None),
            }
        } else { None };

        let effort = resolved_expert.as_ref().and_then(|(_, raw)| expert_reasoning_effort(raw));
        let (role, sys, allowed_tools) = if let Some((expert, raw)) = resolved_expert.as_ref() {
            let eff_sys = explicit_sys.unwrap_or_else(|| resolve_effective_expert_prompt(expert, raw));
            let eff_tools = match (resolve_effective_expert_tools(expert, raw), explicit_tools) {
                (Some(saved), Some(req)) if !saved.iter().any(|n| n == "*") => Some(saved.into_iter().filter(|n| req.iter().any(|r| r == "*" || r == n)).collect()),
                (saved, req) => req.or(saved),
            };
            (expert.name.clone(), eff_sys, eff_tools)
        } else {
            (role_arg.unwrap_or("Subagent").to_string(), explicit_sys.unwrap_or_default(), explicit_tools)
        };
        let opts = SubagentSpawnOptions {
            model_override: first_str_arg(&args, &["model"]).map(ToString::to_string),
            execution_backend, model_tier, reasoning_effort: explicit_effort, allowed_tools,
            worktree: args.get("worktree").and_then(Value::as_bool).unwrap_or(false),
            timeout_secs: args.get("timeout_secs").and_then(Value::as_u64).filter(|&n| n > 0),
            cluster_id: first_str_arg(&args, &["cluster_id"]).map(ToString::to_string),
            depth: 0,
            max_depth: args.get("max_depth").and_then(Value::as_u64).map(|n| (n as u8).clamp(1, HARD_MAX_SUBAGENT_DEPTH)).unwrap_or(DEFAULT_SUBAGENT_MAX_DEPTH),
            isolation: first_str_arg(&args, &["isolation"]).map(ToString::to_string),
        };
        let bg = args.get("background").and_then(Value::as_bool).unwrap_or(false);
        let max_steps = args.get("max_steps").and_then(Value::as_u64).filter(|&n| n > 0).unwrap_or(24) as usize;
        match self.mgr.spawn_with_reasoning(ctx, role, sys, prompt.to_string(), bg, max_steps, opts, effort, resolved_expert.as_ref().map(|(_, r)| r)) {
            Ok(snap) => format_spawn_outcome(&snap, "subagent_failed", &format!("Subagent {} ({})", snap.task_id, snap.role), "subagent did not complete"),
            Err(e) => ToolExecutionResult::err_structured("subagent_error", e, None),
        }
    }
}

struct ListExpertsTool { mgr: Arc<SubagentManager> }

impl ToolHandler for ListExpertsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "list_experts".into(),
                description: "List all active, subagent-callable Expert personas stored in Nola (name, id, role, description, configured tool suite, and model override).".into(),
                parameters: json!({"type": "object", "properties": {}, "required": []}),
            },
            tier: ToolTier::Deferred, domain: CapabilityDomain::System, read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let raw_records = match self.mgr.store.list_module_records::<Value>("expert_peer") {
            Ok(r) => r,
            Err(e) => return ToolExecutionResult::err_structured("expert_unavailable", e.to_string(), None),
        };
        let experts: Vec<Value> = raw_records.into_iter().filter(is_callable_expert_record).map(|v| {
            let sys = v["system_prompt"].as_str().filter(|s| !s.trim().is_empty())
                .or_else(|| v.pointer("/defaults/systemPrompt").and_then(Value::as_str)).unwrap_or("");
            let tools = v.get("allowed_tools").and_then(Value::as_array).filter(|a| !a.is_empty())
                .or_else(|| v.pointer("/defaults/allowedTools").and_then(Value::as_array)).cloned().unwrap_or_default();
            json!({
                "id": v.get("id").and_then(Value::as_str).unwrap_or(""),
                "name": v.get("name").and_then(Value::as_str).unwrap_or(""),
                "role": v.get("role").and_then(Value::as_str).unwrap_or("specialist"),
                "description": v.get("description").and_then(Value::as_str).unwrap_or(""),
                "has_system_prompt": !sys.trim().is_empty(), "allowed_tools": tools, "subagent_callable": true,
                "execution_backend": crate::expert_executor::read_expert_backend(&v),
                "reasoning_effort": expert_reasoning_effort(&v), "model_override": expert_model_override(&v),
            })
        }).collect();
        let summary = if experts.is_empty() { "No saved ExpertPeer personas found.".into() } else {
            let names: Vec<_> = experts.iter().filter_map(|e| e["name"].as_str()).collect();
            format!("Found {} saved expert(s): {}", experts.len(), names.join(", "))
        };
        ToolExecutionResult::ok_structured(json!({"count": experts.len(), "experts": experts}), summary)
    }
}

pub struct ListExecutionTargetsTool { store: Store }
impl ListExecutionTargetsTool { pub fn new(store: Store) -> Self { Self { store } } }

impl ToolHandler for ListExecutionTargetsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "list_execution_targets".into(),
                description: "Discover local execution backends (Nola native and installed external CLI agents), configured model tiers (fast/balanced/strong), and saved callable experts for spawn_agent or delegate_expert. Discover child Bots and paired devices via verify_work action nodes.".into(),
                parameters: json!({"type": "object", "properties": {}, "required": []}),
            },
            tier: ToolTier::Deferred, domain: CapabilityDomain::System, read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let payload = crate::expert_executor::list_execution_targets(&self.store);
        let backend_count = payload.get("backends").and_then(Value::as_array).map(Vec::len)
            .unwrap_or_else(|| usize::from(payload.get("nola").is_some()) + payload.get("external_backends").and_then(Value::as_array).map_or(0, Vec::len));
        let expert_count = payload.get("experts").and_then(Value::as_array).map_or(0, Vec::len);
        ToolExecutionResult::ok_structured(payload, format!("Listed {backend_count} execution backend(s) and {expert_count} callable expert(s)"))
    }
}

struct DelegateExpertTool { mgr: Arc<SubagentManager> }

impl ToolHandler for DelegateExpertTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "delegate_expert".into(),
                description: "Invoke a local saved Expert persona by its unique ID or an unambiguous name as a subagent with its configured system prompt, selected tool suite, and model override. Call list_experts first if you need to discover saved experts. If delegation fails, tell the user which expert did not complete and why before offering your own answer. Attribute only a completed expert result to that expert.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "expert_name": {"type": "string", "description": "Saved expert name or ID"},
                        "expert_id": {"type": "string", "description": "Optional alias for expert_name (expert ID)"},
                        "prompt": {"type": "string", "description": "Actionable subtask prompt for the expert"},
                        "task": {"type": "string", "description": "Optional alias for prompt"},
                        "background": {"type": "boolean", "description": "Run asynchronously (default false)"},
                        "worktree": {"type": "boolean", "description": "Isolate execution in a dedicated git worktree or CoW sandbox (default false)"},
                        "isolation": {"type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Optional workspace isolation backend: auto, worktree, cow, or layerfs"},
                        "timeout_secs": {"type": "integer", "description": "Watchdog timeout in seconds (default 600)"},
                        "model": {"type": "string", "description": "Optional explicit model ID, connection:model, profile ID, or external agent model override."},
                        "reasoning_effort": {"type": "string", "enum": ["low", "medium", "high", "max"], "description": "Optional reasoning effort override for the delegated expert."}
                    },
                    "required": ["expert_name", "prompt"]
                }),
            },
            tier: ToolTier::Deferred, domain: CapabilityDomain::System, read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(name) = first_str_arg(&args, &["expert_name", "expert_id", "expert", "name", "role"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'expert_name'", None);
        };
        let Some(prompt) = first_str_arg(&args, &["prompt", "task", "instructions", "message"]) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'prompt'", None);
        };
        let explicit_effort = match parse_reasoning_effort_arg(&args) { Ok(v) => v, Err(e) => return e };
        let (expert, raw) = match find_callable_expert(&self.mgr.store, name) {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                let recs = match self.mgr.store.list_module_records::<Value>("expert_peer") {
                    Ok(r) => r,
                    Err(e) => return ToolExecutionResult::err_structured("expert_unavailable", e.to_string(), None),
                };
                let avail: Vec<_> = recs.iter().filter(|v| is_callable_expert_record(v)).filter_map(|v| v["name"].as_str()).filter(|s| !s.is_empty()).collect();
                let detail = if avail.is_empty() { format!("expert peer '{name}' not found (no saved experts exist)") }
                    else { format!("expert peer '{name}' not found; available experts: {}", avail.join(", ")) };
                return ToolExecutionResult::err_structured("expert_not_found", detail, None);
            }
            Err(msg) => return ToolExecutionResult::err_structured("expert_unavailable", msg, None),
        };
        let opts = SubagentSpawnOptions {
            model_override: first_str_arg(&args, &["model"]).map(ToString::to_string),
            reasoning_effort: explicit_effort, allowed_tools: resolve_effective_expert_tools(&expert, &raw),
            worktree: args.get("worktree").and_then(Value::as_bool).unwrap_or(false),
            timeout_secs: args.get("timeout_secs").and_then(Value::as_u64).filter(|&n| n > 0),
            isolation: first_str_arg(&args, &["isolation"]).map(ToString::to_string),
            ..SubagentSpawnOptions::default()
        };
        let bg = args.get("background").and_then(Value::as_bool).unwrap_or(false);
        match self.mgr.spawn_with_reasoning(ctx, expert.name.clone(), resolve_effective_expert_prompt(&expert, &raw), prompt.to_string(), bg, 24, opts, expert_reasoning_effort(&raw), Some(&raw)) {
            Ok(snap) => format_spawn_outcome(&snap, "delegate_failed", &format!("Delegated to expert '{}'", expert.name), "delegated expert did not complete"),
            Err(e) => ToolExecutionResult::err_structured("delegate_error", e, Some(json!({"expert_id": expert.id, "expert_name": expert.name, "status": "failed", "has_expert_output": false}))),
        }
    }
}

struct TaskControlTool { mgr: Arc<SubagentManager> }

impl ToolHandler for TaskControlTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "task_control".into(),
                description: "Inspect, wait on (single task_id or parallel task_ids with wait_mode=any|all), stop, or message spawned subagent tasks (action: list|read|wait|stop|send_message).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["list", "read", "wait", "stop", "send_message"]},
                        "task_id": {"type": "string"},
                        "task_ids": {"type": "array", "items": {"type": "string"}, "description": "Parallel task IDs for action=wait"},
                        "wait_mode": {"type": "string", "enum": ["any", "all"], "description": "Parallel wait mode (default 'all')"},
                        "wait_ms": {"type": "integer", "description": "Max wait in ms (default 30000, max 300000; wakes immediately when a task finishes — prefer 60000-180000 for long subagents instead of short polling)"},
                        "message": {"type": "string"}
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred, domain: CapabilityDomain::System, read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let caller_session = (!ctx.session_id.trim().is_empty()).then_some(ctx.session_id.trim());
        let verify_owner = |id: &str| -> Result<SubagentTaskSnapshot, String> {
            let snap = self.mgr.read(id)?;
            if caller_session.is_some_and(|sid| !self.mgr.is_ancestor_or_owner(sid, &snap)) { return Err(format!("unknown task '{id}'")); }
            Ok(snap)
        };
        let action = match first_str_arg(&args, &["action"]).unwrap_or("list").to_ascii_lowercase().as_str() {
            "list" => "list", "read" | "status" | "get" => "read", "wait" => "wait",
            "stop" | "cancel" | "kill" => "stop", "send_message" | "send" | "message" => "send_message",
            other => return ToolExecutionResult::err_structured("invalid_action", format!("unsupported task_control action '{other}'"), None),
        };
        let task_id_arg = first_str_arg(&args, &["task_id", "id"]);
        let require_owned = |missing_msg: &str| -> Result<(&str, SubagentTaskSnapshot), ToolExecutionResult> {
            let Some(id) = task_id_arg else { return Err(ToolExecutionResult::err_structured("missing_param", missing_msg, None)); };
            verify_owner(id).map(|s| (id, s)).map_err(|e| ToolExecutionResult::err_structured("task_error", e, None))
        };

        match action {
            "list" => {
                let tasks = caller_session.map_or_else(|| self.mgr.list(), |sid| self.mgr.list_for_parent(sid));
                let count = tasks.len();
                ToolExecutionResult::ok_structured(json!({"count": count, "tasks": tasks}), format!("Listed {count} subagent task(s)"))
            }
            "read" => match require_owned("missing 'task_id'") {
                Ok((id, s)) => ToolExecutionResult::ok_structured(serde_json::to_value(&s).unwrap_or(json!({})), format!("Read task {id} ({:?})", s.status)),
                Err(e) => e,
            },
            "wait" => {
                let wait_ms = args.get("wait_ms").and_then(Value::as_u64).unwrap_or(30_000);
                let wait_mode = match first_str_arg(&args, &["wait_mode"]).unwrap_or("all").to_ascii_lowercase().as_str() {
                    "any" => WaitMode::Any, "all" => WaitMode::All,
                    other => return ToolExecutionResult::err_structured("invalid_param", format!("unsupported wait_mode '{other}'; expected 'any' or 'all'"), None),
                };
                let cancel = ctx.cancel.as_deref();
                if let Some(arr) = args.get("task_ids").and_then(Value::as_array) {
                    let ids: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect();
                    if ids.is_empty() { return ToolExecutionResult::err_structured("missing_param", "'task_ids' array must not be empty", None); }
                    for id in &ids { if let Err(e) = verify_owner(id) { return ToolExecutionResult::err_structured("task_error", e, None); } }
                    match self.mgr.wait_many_cancellable(&ids, wait_mode, wait_ms, cancel) {
                        Ok(tasks) => {
                            let (finished, total) = (tasks.iter().filter(|s| s.status != TaskStatus::Running).count(), tasks.len());
                            ToolExecutionResult::ok_structured(
                                json!({"wait_mode": wait_mode, "completed_count": finished, "total": total, "tasks": tasks}),
                                format!("Waited ({wait_mode:?}) for {total} task(s): {finished} finished"),
                            )
                        }
                        Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                    }
                } else {
                    let (id, _) = match require_owned("missing 'task_id' or 'task_ids'") { Ok(v) => v, Err(e) => return e };
                    match self.mgr.wait_cancellable(id, wait_ms, cancel) {
                        Ok(s) => ToolExecutionResult::ok_structured(serde_json::to_value(&s).unwrap_or(json!({})), format!("Waited for task {id} ({:?})", s.status)),
                        Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                    }
                }
            }
            "stop" => {
                let (id, _) = match require_owned("missing 'task_id'") { Ok(v) => v, Err(e) => return e };
                match self.mgr.stop(id) {
                    Ok(s) => ToolExecutionResult::ok_structured(serde_json::to_value(&s).unwrap_or(json!({})), format!("Stopped task {id}")),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            "send_message" => {
                let (id, _) = match require_owned("missing 'task_id'") { Ok(v) => v, Err(e) => return e };
                let msg = args.get("message").and_then(Value::as_str).unwrap_or("").to_string();
                match self.mgr.send_message(id, msg) {
                    Ok(queued) => ToolExecutionResult::ok_structured(json!({"task_id": id, "queued_messages": queued}), format!("Queued message to task {id}")),
                    Err(e) => ToolExecutionResult::err_structured("task_error", e, None),
                }
            }
            other => ToolExecutionResult::err_structured("invalid_action", format!("unsupported task_control action '{other}'"), None),
        }
    }
}
