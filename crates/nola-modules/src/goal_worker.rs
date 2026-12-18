// SPDX-License-Identifier: Apache-2.0
//! Autonomous Goal Execution Worker (`GoalWorker`):
//! Durable lease acquisition/renewal, exponential retry backoff (`30s * 2^attempt`, capped at 30m),
//! `needs_user` pause/resume transitions, and autonomous background polling via
//! `spawn_background_goal_worker`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HttpModelCaller,
    ModelCaller,
};
use nola_store::Store;
use nola_tools::{path_within_workspace, SandboxMode, ToolContext};
use nola_types::{now_ms, FrozenSystemBlock, GoalStatus, HostCapabilities, ModelRouteConfig};

use crate::goals_sops::{GoalCompleteTool, GoalRecord, GoalRunEvidence, KIND_GOAL};
use crate::ModulesSuite;

pub const DEFAULT_GOAL_LEASE_MS: i64 = 120_000;
pub const BASE_RETRY_BACKOFF_MS: i64 = 30_000;
pub const MAX_RETRY_BACKOFF_MS: i64 = 30 * 60 * 1_000;
pub const MAX_GOAL_RETRIES: u32 = 5;

/// Exponential retry backoff: `30s * 2^attempt`, capped at `30m` (1,800,000 ms).
pub fn retry_backoff_ms(attempt: u32) -> i64 {
    let shift = attempt.min(20);
    let factor = 1i64.checked_shl(shift).unwrap_or(i64::MAX);
    BASE_RETRY_BACKOFF_MS
        .saturating_mul(factor)
        .min(MAX_RETRY_BACKOFF_MS)
}

pub struct GoalWorker;

impl GoalWorker {
    /// Attempt to durably acquire an execution lease on a goal (`Pending` whose retry window
    /// has elapsed, or `Running` whose prior lease expired).
    pub fn try_acquire_lease(
        store: &Store,
        goal_id: &str,
        lease_ms: i64,
        now: i64,
    ) -> Result<Option<GoalRecord>, String> {
        store
            .update_module_record(KIND_GOAL, goal_id, |goal: &mut GoalRecord| {
                if !Self::is_runnable(goal, now) {
                    return false;
                }
                goal.status = GoalStatus::Running;
                goal.lease_until_ms = Some(now.saturating_add(lease_ms.max(1_000)));
                goal.updated_at_ms = now;
                true
            })
            .map_err(|e| e.to_string())
    }

    fn is_runnable(goal: &GoalRecord, now: i64) -> bool {
        match goal.status {
            GoalStatus::Pending => {
                goal.needs_user_question.is_none()
                    && goal.next_retry_at_ms.is_none_or(|retry| retry <= now)
            }
            GoalStatus::Running => goal.lease_until_ms.is_none_or(|until| until <= now),
            _ => false,
        }
    }

    pub fn renew_lease(
        store: &Store,
        goal_id: &str,
        lease_ms: i64,
        now: i64,
    ) -> Result<GoalRecord, String> {
        let goal = store
            .get_module_record::<GoalRecord>(KIND_GOAL, goal_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("unknown goal '{goal_id}'"))?;
        Self::renew_owned_lease(store, goal_id, goal.lease_until_ms, lease_ms, now)
    }

    fn renew_owned_lease(
        store: &Store,
        id: &str,
        deadline: Option<i64>,
        lease_ms: i64,
        now: i64,
    ) -> Result<GoalRecord, String> {
        store
            .update_module_record(KIND_GOAL, id, |goal: &mut GoalRecord| {
                if goal.status != GoalStatus::Running
                    || goal.lease_until_ms != deadline
                    || deadline.is_none_or(|d| d <= now)
                {
                    return false;
                }
                goal.lease_until_ms = Some(now.saturating_add(lease_ms.max(1_000)));
                goal.updated_at_ms = now;
                true
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("goal '{id}' lease no longer active"))
    }

    /// Pause a goal in `needs_user` state with an explicit question awaiting user input.
    pub fn mark_needs_user(
        store: &Store,
        goal_id: &str,
        question: &str,
    ) -> Result<GoalRecord, String> {
        let q = question.trim();
        if q.is_empty() {
            return Err("needs_user question must not be empty".into());
        }
        let ts = now_ms();
        store
            .update_module_record(KIND_GOAL, goal_id, |goal: &mut GoalRecord| {
                goal.status = GoalStatus::Paused;
                goal.lease_until_ms = None;
                goal.needs_user_question = Some(q.to_string());
                goal.progress_notes.push(format!("[needs_user] {q}"));
                goal.updated_at_ms = ts;
                true
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("goal '{goal_id}' not found"))
    }

    /// Resume a paused/`needs_user` goal with the user's answer so the worker picks it up again.
    pub fn resume_from_user_input(
        store: &Store,
        goal_id: &str,
        user_answer: &str,
    ) -> Result<GoalRecord, String> {
        let trimmed = user_answer.trim();
        let ts = now_ms();
        store
            .update_module_record(KIND_GOAL, goal_id, |goal: &mut GoalRecord| {
                if !trimmed.is_empty() {
                    goal.progress_notes.push(format!("[user_answer] {trimmed}"));
                }
                goal.needs_user_question = None;
                goal.next_retry_at_ms = None;
                goal.lease_until_ms = None;
                goal.status = GoalStatus::Pending;
                goal.updated_at_ms = ts;
                true
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("goal '{goal_id}' not found"))
    }

    /// Record a failed execution attempt and schedule exponential retry backoff (`30s * 2^attempt`, capped at `30m`).
    pub fn schedule_retry_backoff(
        store: &Store,
        goal_id: &str,
        error: &str,
        now: i64,
    ) -> Result<GoalRecord, String> {
        store
            .update_module_record(KIND_GOAL, goal_id, |goal: &mut GoalRecord| {
                Self::record_retry(goal, error, now);
                true
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("unknown goal '{goal_id}'"))
    }

    fn record_retry(goal: &mut GoalRecord, error: &str, now: i64) {
        let attempt = goal.retry_count;
        goal.retry_count = goal.retry_count.saturating_add(1);
        goal.lease_until_ms = None;
        if goal.retry_count >= MAX_GOAL_RETRIES {
            goal.status = GoalStatus::Failed;
            goal.next_retry_at_ms = None;
            goal.progress_notes.push(format!(
                "[failed after {} retries] {error}",
                goal.retry_count
            ));
        } else {
            let delay = retry_backoff_ms(attempt);
            goal.status = GoalStatus::Pending;
            goal.next_retry_at_ms = Some(now.saturating_add(delay));
            goal.progress_notes.push(format!(
                "[retry #{} scheduled in {}s] {error}",
                goal.retry_count,
                delay / 1000
            ));
        }
        goal.updated_at_ms = now;
    }

    /// List goals currently eligible for autonomous execution (due pending goals or expired leases).
    pub fn find_runnable_goals(store: &Store, now: i64) -> Vec<GoalRecord> {
        let mut goals: Vec<GoalRecord> = store
            .list_module_records(KIND_GOAL)
            .unwrap_or_default()
            .into_iter()
            .filter(|g| Self::is_runnable(g, now))
            .collect();
        goals.sort_by_key(|g| g.updated_at_ms);
        goals
    }

    /// Backward-compatible single-goal executor returning `nola_types::GoalRecord`.
    pub fn execute_goal(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        route: ModelRouteConfig,
        policy: EffectivePolicy,
        goal_id: &str,
        max_steps: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<nola_types::GoalRecord, String> {
        Self::execute_goal_ext(suite, caller, route, policy, goal_id, max_steps, cancel)
            .map(GoalRecord::into_base)
    }

    /// Execute a persisted goal end-to-end with durable lease acquisition/renewal,
    /// `goal_complete` / `needs_user` preservation, and exponential retry backoff on failure.
    pub fn execute_goal_ext(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        route: ModelRouteConfig,
        policy: EffectivePolicy,
        goal_id: &str,
        max_steps: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<GoalRecord, String> {
        let now = now_ms();
        let goal = suite
            .get_record::<GoalRecord>(KIND_GOAL, goal_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("goal '{goal_id}' not found"))?;
        let goal_ws_buf = PathBuf::from(&goal.workspace_root);
        let goal_ws = goal_ws_buf.as_path();
        if !path_within_workspace(&suite.workspace_root, goal_ws) {
            let reason = format!(
                "goal workspace '{}' escapes active workspace root '{}'",
                goal.workspace_root,
                suite.workspace_root.display()
            );
            let mut failed_goal = goal;
            failed_goal.status = GoalStatus::Failed;
            failed_goal.progress_notes.push(format!("Blocked: {reason}"));
            failed_goal.updated_at_ms = now;
            let _ = suite.store.put_module_record(KIND_GOAL, goal_id, &failed_goal);
            return Err(reason);
        }

        let goal = Self::try_acquire_lease(&suite.store, goal_id, DEFAULT_GOAL_LEASE_MS, now)?
            .ok_or_else(|| format!("goal '{goal_id}' is not ready to run"))?;
        let run_cancel = Arc::new(AtomicBool::new(cancel.load(Ordering::Acquire)));

        let mut registry = suite.tool_registry();
        let evidence = Arc::new(std::sync::Mutex::new(GoalRunEvidence::default()));
        registry.register(Arc::new(GoalCompleteTool::for_run(goal.clone(), Arc::clone(&evidence))));
        let engine = AgentEngine::new(suite.store.clone(), Arc::new(registry), caller);

        let mut ctx = ToolContext::new(goal_ws);
        ctx.permission_profile = policy.profile;
        ctx.network_allowed = policy.network_allowed;
        ctx.sandbox_mode = SandboxMode::from_env();
        ctx.cancel = Some(Arc::clone(&run_cancel));

        let criteria_block = if goal.acceptance_criteria.is_empty() {
            String::new()
        } else {
            format!(
                "\nAcceptance criteria:\n- {}",
                goal.acceptance_criteria.join("\n- ")
            )
        };
        let hooks = crate::local_models_plugins::load_configured_hooks(
            &suite.store,
            goal_ws,
            suite.user_home.as_deref(),
            policy.workspace_trusted,
        );
        let run_cfg = AgentRunConfig {
            session_id: Some(goal.worker_session_id()),
            resume: true,
            route,
            frozen_system_blocks: vec![FrozenSystemBlock {
                id: "goal_worker".into(),
                text: format!(
                    "You are executing an autonomous Nola Goal.\n\
                     Goal ID: {}\n\
                     Title: {}\n\
                     Workspace: {}{}\n\
                     Verify all changes with real commands/tests and call `goal_complete` when done (or `goal_manage(action: \"update\", status: \"needs_user\")` if blocked on user input).",
                    goal.id, goal.title, goal.workspace_root, criteria_block
                ),
            }],
            host_capabilities: HostCapabilities {
                interactive_user_input: false,
                network_allowed: policy.network_allowed,
            },
            policy,
            hooks,
            approval: None,
            max_steps,
            force_tool_set: ForceToolSet::Auto,
            stream: false,
            json_schema: None,
            cancel: Arc::clone(&run_cancel),
            auto_recall_memory: true,
            inbox: None,
        };

        // Renew independently of model/tool events: a single quiet call may outlast the lease.
        let mut deadline = goal.lease_until_ms;
        let result = std::thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let mut until = deadline;
            let run_cancel = &run_cancel;
            let cancel = &cancel;
            let heartbeat = scope.spawn(move || {
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    wait.recv_timeout(Duration::from_millis(250))
                {
                    if cancel.load(Ordering::Acquire) {
                        run_cancel.store(true, Ordering::Release);
                        break;
                    }
                    let ts = now_ms();
                    if until.is_some_and(|end| end - ts > DEFAULT_GOAL_LEASE_MS / 2) {
                        // Pause, delete and reassignment revoke an in-flight lease even between renewals.
                        let owned = matches!(
                            suite.store.get_module_record::<GoalRecord>(KIND_GOAL, goal_id),
                            Ok(Some(current)) if current.status == GoalStatus::Running && current.lease_until_ms == until
                        );
                        if !owned {
                            run_cancel.store(true, Ordering::Release);
                            break;
                        }
                        continue;
                    }
                    match Self::renew_owned_lease(
                        &suite.store,
                        goal_id,
                        until,
                        DEFAULT_GOAL_LEASE_MS,
                        ts,
                    ) {
                        Ok(record) => until = record.lease_until_ms,
                        Err(_) => {
                            run_cancel.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
                until
            });
            let result = engine.run(&ctx, &goal.objective, run_cfg, |event| {
                if let nola_engine::AgentEvent::ToolFinished { name, call_id, is_error, .. } = event {
                    if !matches!(name.as_str(), "goal_complete" | "goal_manage") {
                        let mut run = evidence.lock().unwrap_or_else(|e| e.into_inner());
                        run.declaration = None;
                        if is_error { run.receipts.remove(&call_id); } else { run.receipts.insert(call_id, name); }
                    }
                }
            });
            drop(done);
            deadline = heartbeat.join().expect("goal lease heartbeat panicked");
            result
        });
        let declaration = evidence.lock().unwrap_or_else(|e| e.into_inner()).declaration.take();
        let finished = suite
            .store
            .update_module_record(KIND_GOAL, goal_id, |current: &mut GoalRecord| {
                if current.status != GoalStatus::Running || current.lease_until_ms != deadline {
                    return false;
                }
                let ts = now_ms();
                current.lease_until_ms = None;
                current.updated_at_ms = ts;
                match &result {
                    Ok(run) if run.cancelled => current.status = GoalStatus::Paused,
                    Ok(run) if declaration.is_some() && run.stop_reason.is_none()
                        && current.acceptance_criteria == goal.acceptance_criteria && current.objective == goal.objective
                        && run.verification.as_ref().is_none_or(|v| v.all_modified_verified) => {
                        current.status = GoalStatus::Completed;
                        current.accepted = true;
                        if let Some(summary) = &declaration { current.progress_notes.push(format!("[complete] {summary}")); }
                    }
                    Ok(run) if max_steps > 0 && run.steps >= max_steps => {
                        current.status = GoalStatus::Pending;
                        current.next_retry_at_ms = None;
                    }
                    Ok(_) => Self::record_retry(current, "turn ended without goal acceptance", ts),
                    Err(e) => Self::record_retry(current, &e.to_string(), ts),
                }
                if let Ok(run) = &result {
                    let summary: String = run.final_text.chars().take(400).collect();
                    current
                        .progress_notes
                        .push(format!("[steps={}] {summary}", run.steps));
                }
                true
            })
            .map_err(|e| e.to_string())?;
        if let Err(e) = result {
            return Err(e.to_string());
        }
        match finished {
            Some(record) => Ok(record),
            None => suite
                .get_record(KIND_GOAL, goal_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("unknown goal '{goal_id}'")),
        }
    }
}

/// Spawn a durable autonomous background worker thread that polls due/resumable goals,
/// acquires leases, executes turns, and exits promptly when `shutdown` is signaled.
pub fn spawn_background_goal_worker<F>(
    store: Store,
    route_provider: F,
    workspace_root: PathBuf,
    shutdown: Arc<AtomicBool>,
) -> JoinHandle<()>
where
    F: Fn() -> Option<ModelRouteConfig> + Send + 'static,
{
    std::thread::Builder::new()
        .name("nola-goal-worker".into())
        .spawn(move || {
            let suite = Arc::new(ModulesSuite::new(store.clone(), workspace_root, None));
            while !shutdown.load(Ordering::Relaxed) {
                let runnable = GoalWorker::find_runnable_goals(&store, now_ms());
                if !runnable.is_empty() {
                    if let Some(route) = route_provider() {
                        if let Ok(client) = HttpModelCaller::new(120) {
                            let caller: Arc<dyn ModelCaller> = Arc::new(client);
                            for goal in runnable {
                                if shutdown.load(Ordering::Relaxed) {
                                    break;
                                }
                                let policy = EffectivePolicy::load(
                                    &suite.workspace_root,
                                    suite.user_home.as_deref(),
                                    false,
                                    Some(nola_types::PermissionProfile::Cautious),
                                    true,
                                );
                                let _ = GoalWorker::execute_goal_ext(
                                    &suite,
                                    Arc::clone(&caller),
                                    route.clone(),
                                    policy,
                                    &goal.id,
                                    24,
                                    Arc::clone(&shutdown),
                                );
                            }
                        }
                    }
                }
                // Sleep 5s in 100ms slices for fast shutdown responsiveness.
                for _ in 0..50 {
                    if shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        })
        .expect("spawn nola-goal-worker thread")
}
