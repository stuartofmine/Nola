// SPDX-License-Identifier: AGPL-3.0-only
//! One loop per run: starts items when what they need is there, waits out
//! limits and lost connections, and ends the run when nothing is left to do.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use super::worker::Outcome;
use super::*;

/// How often a loop looks again when nobody wakes it. Other processes change the store too.
const POLL: Duration = Duration::from_secs(1);
const DEFAULT_MAX_CONCURRENT_PER_BACKEND: usize = 16;
/// Attempts per instruction, the first one included.
const MAX_ATTEMPTS: u32 = 6;
/// A limit that ends later than this is reported at once, so the work can go to another agent.
const LONGEST_QUOTA_WAIT_MS: i64 = 30 * 60 * 1000;

fn changes() -> &'static (Mutex<u64>, Condvar) {
    static CHANGES: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
    CHANGES.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Wake every scheduler loop and every `await_run` caller.
pub(super) fn notify_scheduler() {
    let (lock, changed) = changes();
    let mut epoch = lock.lock().unwrap_or_else(|e| e.into_inner());
    *epoch = epoch.wrapping_add(1);
    changed.notify_all();
}

pub(super) fn current_epoch() -> u64 { *changes().0.lock().unwrap_or_else(|e| e.into_inner()) }

/// Wait for the next change. Returns at once when something changed after `seen`.
pub(super) fn wait_for_change(seen: u64, timeout: Duration) {
    let (lock, changed) = changes();
    let epoch = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *epoch == seen { let _ = changed.wait_timeout(epoch, timeout); }
}

fn max_concurrent_per_backend() -> usize {
    std::env::var("NOLA_ORCHESTRATOR_MAX_PER_BACKEND").ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_PER_BACKEND).clamp(1, 64)
}

pub fn check_usage_entry_quota_limited(entry: &Value) -> Option<String> {
    let quota = entry.get("usage_quota").filter(|v| !v.is_null()).unwrap_or(entry);
    if quota["limit_reached"].as_bool() == Some(true) || quota["allowed"].as_bool() == Some(false) {
        return Some(quota["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("quota limit reached").to_string());
    }
    None
}

/// The limit an agent is at right now, and when it ends if the service says so.
pub(super) fn quota_limit(backend: &str, refresh: bool) -> Option<(String, Option<i64>)> {
    if !is_external_backend(Some(backend)) { return None; }
    crate::execution_backends::query_usage(Some(backend), refresh).into_iter().find_map(|entry| {
        let reason = check_usage_entry_quota_limited(&entry)?;
        let reset = entry.pointer("/usage_quota/reset_at").and_then(Value::as_i64).map(|secs| secs * 1000).filter(|at| *at > now_ms());
        Some((reason, reset))
    })
}

fn other_agents(exhausted: &str) -> String {
    let free: Vec<String> = crate::execution_backends::query_usage(None, false).iter().filter_map(|entry| {
        let id = entry["id"].as_str().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(exhausted))?;
        (entry["available"].as_bool() == Some(true) && check_usage_entry_quota_limited(entry).is_none()).then(|| id.to_owned())
    }).collect();
    if free.is_empty() { "No other installed agent is available".into() } else { format!("Available instead: {}", free.join(", ")) }
}

fn in_words(ms: i64) -> String {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    match (minutes / 60, minutes % 60) { (0, m) => format!("{m} min"), (h, 0) => format!("{h} h"), (h, m) => format!("{h} h {m} min") }
}

/// Decide what follows an attempt that stopped on a limit or a lost connection.
fn next_try(item: &mut WorkItem, quota: bool, reset_at: Option<i64>, reason: String) {
    item.state.attempts += 1;
    let now = now_ms();
    if quota {
        if let Some(at) = reset_at.filter(|at| at - now > LONGEST_QUOTA_WAIT_MS) {
            item.status = WorkItemStatus::Failed;
            item.error = Some(format!("{reason}. The limit of {} ends in {}. {}", item.backend, in_words(at - now), other_agents(&item.backend)));
            return;
        }
    }
    if item.state.attempts >= MAX_ATTEMPTS {
        item.status = WorkItemStatus::Failed;
        item.error = Some(if quota { format!("{reason}. Still limited after {MAX_ATTEMPTS} attempts. {}", other_agents(&item.backend)) }
            else { format!("{reason}. Gave up after {MAX_ATTEMPTS} attempts") });
        return;
    }
    // 1, 2, 4, 8, 15 minutes for a limit without a known end; 3, 6, 12, 24, 48 seconds for a connection.
    let step = item.state.attempts - 1;
    let wait = if quota { (60_000i64 << step).min(15 * 60_000) } else { 3_000i64 << step };
    let at = reset_at.filter(|_| quota).map_or(now + wait, |at| at + 5_000);
    item.status = if quota { WorkItemStatus::WaitingQuota } else { WorkItemStatus::Queued };
    item.state.retry_at_ms = Some(at);
    item.error = Some(format!("{reason} (attempt {} of {MAX_ATTEMPTS} starts in {})", item.state.attempts + 1,
        if at - now < 60_000 { format!("{} s", (at - now + 999) / 1000) } else { in_words(at - now) }));
}

/// Keeps count of what is running. Dropped on every way out of a worker thread.
struct WorkerSlot { orch: &'static ExternalAgentOrchestrator, backend: String, id: String, active: Arc<Mutex<HashSet<String>>> }

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.active.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        if let Some(count) = self.orch.backend_in_flight.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&self.backend) {
            *count = count.saturating_sub(1);
        }
        notify_scheduler();
    }
}

impl ExternalAgentOrchestrator {
    fn take_slot(&'static self, item: &WorkItem, active: &Arc<Mutex<HashSet<String>>>) -> Option<WorkerSlot> {
        let mut in_flight = self.backend_in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let count = in_flight.entry(item.backend.clone()).or_insert(0);
        if *count >= max_concurrent_per_backend() { return None; }
        *count += 1;
        active.lock().unwrap_or_else(|e| e.into_inner()).insert(item.id.clone());
        Some(WorkerSlot { orch: self, backend: item.backend.clone(), id: item.id.clone(), active: Arc::clone(active) })
    }

    pub(super) fn run_scheduler_loop(&'static self, store: Store, run_id: String, owner: Value, cancel: Arc<AtomicBool>, sources: WorkerSources) {
        /// Gives the run up when the loop ends, also on a panic, but never a run another loop has taken over.
        struct Ownership { orch: &'static ExternalAgentOrchestrator, store: Store, run_id: String, owner: Value, cancel: Arc<AtomicBool> }
        impl Drop for Ownership {
            fn drop(&mut self) {
                let mut cancels = self.orch.run_cancels.lock().unwrap_or_else(|e| e.into_inner());
                if cancels.get(&self.run_id).is_some_and(|(_, flag)| Arc::ptr_eq(flag, &self.cancel)) { cancels.remove(&self.run_id); }
                drop(cancels);
                let key = owner_key(&self.run_id);
                let _ = self.store.with_write_tx(|tx| if tx.get_kv(&key)?.as_ref() == Some(&self.owner) { tx.delete_kv(&key).map(|_| ()) } else { Ok(()) });
                notify_scheduler();
            }
        }
        let _ownership = Ownership { orch: self, store: store.clone(), run_id: run_id.clone(), owner: owner.clone(), cancel: Arc::clone(&cancel) };
        let active: Arc<Mutex<HashSet<String>>> = Arc::default();
        let began = std::time::Instant::now();

        loop {
            let epoch = current_epoch();
            // Before the items are read: a worker saves its result first and leaves this set afterwards.
            let running = active.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let loaded = store.with_read_snapshot(|view| {
                let Some(run) = view.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &run_id)? else { return Ok(None) };
                let items = load_run_items(view, &run)?;
                Ok(Some((run, items)))
            });
            let (run, items) = match loaded {
                Ok(Some(loaded)) => loaded,
                // The run was deleted with its conversation. Its workers still have to stop.
                Ok(None) => {
                    cancel.store(true, Ordering::Relaxed);
                    if running.is_empty() { break; }
                    wait_for_change(epoch, POLL);
                    continue;
                }
                Err(error) => {
                    eprintln!("nola: orchestration run {run_id} is waiting for the database: {error}");
                    wait_for_change(epoch, POLL);
                    continue;
                }
            };
            if run.status == OrchestrationRunStatus::Cancelled { cancel.store(true, Ordering::Relaxed); }
            if cancel.load(Ordering::Relaxed) {
                if !running.is_empty() { wait_for_change(epoch, POLL); continue; }
                if run.status == OrchestrationRunStatus::Running {
                    let _ = stop_persisted_run_preserving_owner(&store, &run_id, &owner);
                }
                give_back_copies(&store, &run, items);
                break;
            }

            let by_id: HashMap<&str, &WorkItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();
            let mut slots_used = running.len();
            let mut wait = POLL;
            for item in items.iter().filter(|item| !running.contains(&item.id)) {
                match item.status {
                    WorkItemStatus::Queued | WorkItemStatus::WaitingQuota => {}
                    // Its result could not be saved, or its thread is gone.
                    WorkItemStatus::Running | WorkItemStatus::Verifying => {
                        let settled = update_item(&store, &item.id, |stored| {
                            if !matches!(stored.status, WorkItemStatus::Running | WorkItemStatus::Verifying) { return Err("changed".into()); }
                            stored.status = WorkItemStatus::Failed;
                            stored.error = Some("the task stopped unexpectedly. Send a follow-up to continue it".into());
                            stored.finished_at_ms = Some(now_ms());
                            (stored.state.active_tool, stored.state.retrying) = (None, None);
                            Ok(())
                        });
                        if settled.is_ok() { wait = Duration::ZERO; }
                        continue;
                    }
                    _ => continue,
                }
                let upstream: Vec<&WorkItem> = item.depends_on.iter().filter_map(|id| by_id.get(id.as_str()).copied()).collect();
                if upstream.iter().any(|dep| matches!(dep.status, WorkItemStatus::Failed | WorkItemStatus::Cancelled | WorkItemStatus::Discarded)) {
                    let settled = update_item(&store, &item.id, |stored| {
                        if !matches!(stored.status, WorkItemStatus::Queued | WorkItemStatus::WaitingQuota) { return Err("changed".into()); }
                        stored.status = WorkItemStatus::Cancelled;
                        stored.error = Some(UPSTREAM_STOPPED.into());
                        stored.finished_at_ms = Some(now_ms());
                        stored.state.retry_at_ms = None;
                        Ok(())
                    });
                    if settled.is_ok() { wait = Duration::ZERO; }
                    continue;
                }
                if !upstream.iter().all(|dep| dep.status.is_dependency_satisfied()) { continue; }
                if let Some(left) = item.state.retry_at_ms.map(|at| at - now_ms()).filter(|left| *left > 0) {
                    wait = wait.min(Duration::from_millis(left as u64));
                    continue;
                }
                if run.max_concurrency.is_some_and(|limit| slots_used >= limit) { break; }
                let Some(slot) = self.take_slot(item, &active) else { continue };
                let retried = item.status == WorkItemStatus::WaitingQuota;
                // Without this record nothing starts, or the item could run twice.
                let Ok(claimed) = update_item(&store, &item.id, |stored| {
                    if !matches!(stored.status, WorkItemStatus::Queued | WorkItemStatus::WaitingQuota) { return Err("changed".into()); }
                    stored.status = WorkItemStatus::Running;
                    stored.error = None;
                    stored.finished_at_ms = None;
                    // The time shown is that of the whole instruction, retries included.
                    if stored.state.attempts == 0 { stored.started_at_ms = Some(now_ms()); stored.state.steps = 0; }
                    stored.state.retry_at_ms = None;
                    (stored.state.active_tool, stored.state.retrying) = (None, None);
                    Ok(())
                }) else { continue };
                slots_used += 1;
                let (store, run, items, cancel) = (store.clone(), run.clone(), items.clone(), Arc::clone(&cancel));
                let sources = sources.clone();
                std::thread::spawn(move || {
                    let _slot = slot;
                    self.work(&store, &run, &items, claimed, retried, &cancel, &sources);
                });
            }
            drop(by_id);
            if active.lock().unwrap_or_else(|e| e.into_inner()).is_empty() && wait > Duration::ZERO && Self::finish_run(&store, &run_id, &owner).unwrap_or(false) {
                if let Some(run) = self.get_run(&store, &run_id).filter(|run| run.status == OrchestrationRunStatus::Completed) {
                    notify_finished(&store, &run, &self.list_work_items_for_run(&store, &run_id), began.elapsed());
                }
                break;
            }
            if wait > Duration::ZERO { wait_for_change(epoch, wait); }
        }
    }

    /// End the run when every item has a result. A follow-up that arrives in between wins.
    fn finish_run(store: &Store, run_id: &str, owner: &Value) -> Result<bool, String> {
        store.with_write_tx(|tx| {
            let mut run = load_run(tx, run_id)?;
            if run.status != OrchestrationRunStatus::Running { return Ok(false); }
            let items = load_run_items(tx, &run)?;
            if !items.iter().all(|item| item.status.is_terminal_for_run()) { return Ok(false); }
            run.status = if !items.iter().any(|i| i.status == WorkItemStatus::Failed) { OrchestrationRunStatus::Completed }
                else if items.iter().any(|i| i.status.is_dependency_satisfied()) { OrchestrationRunStatus::PartialFailed }
                else { OrchestrationRunStatus::Failed };
            run.updated_at_ms = now_ms();
            tx.put_module_record(KIND_ORCHESTRATION_RUN, run_id, &run)?;
            if tx.get_kv(&owner_key(run_id))?.as_ref() == Some(owner) { tx.delete_kv(&owner_key(run_id))?; }
            Ok(true)
        }).map_err(plain)
    }

    /// Run one attempt of an item and record what came of it.
    fn work(&self, store: &Store, run: &OrchestrationRun, items: &[WorkItem], mut item: WorkItem, retried: bool, cancel: &Arc<AtomicBool>, sources: &WorkerSources) {
        let root = Path::new(&run.workspace_root);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker::attempt(store, run, items, &mut item, retried, cancel, sources)))
            .unwrap_or_else(|payload| {
                let message = payload.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| payload.downcast_ref::<String>().cloned());
                Outcome::Failed(format!("the task crashed: {}", message.as_deref().unwrap_or("unknown reason")))
            });
        // Held until the result is saved: a merge moves the work out of the copy.
        let merging = (matches!(outcome, Outcome::Done(WorkItemStatus::ReadyToMerge)) && run.merge_policy == MergePolicy::AllowAll)
            .then(|| workspace::merge_guard(store));
        let persisted_cancelled = store
            .with_read_snapshot(|view| {
                let run_cancelled = view
                    .get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, &run.id)?
                    .is_some_and(|r| r.status != OrchestrationRunStatus::Running);
                let item_cancelled = view
                    .get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, &item.id)?
                    .is_some_and(|i| i.status == WorkItemStatus::Cancelled);
                Ok(run_cancelled || item_cancelled)
            })
            .unwrap_or(false);
        item.error = None;
        (item.state.active_tool, item.state.retrying) = (None, None);
        match outcome {
            _ if cancel.load(Ordering::Relaxed) || persisted_cancelled => item.status = WorkItemStatus::Cancelled,
            Outcome::Done(status) => {
                item.status = status;
                item.state.followup = None;
                item.state.attempts = 0;
                if merging.is_some() { item.error = workspace::merge(root, &mut item).err(); }
            }
            Outcome::Failed(error) => {
                (item.status, item.error) = (WorkItemStatus::Failed, Some(error));
                // What it got done can be looked at before it goes on or is given up.
                if let Err(error) = workspace::count_changes(root, &mut item) { eprintln!("nola: could not read the changes of {}: {error}", item.id); }
            }
            Outcome::Retry { quota, reset_at, reason } => next_try(&mut item, quota, reset_at, reason),
        }
        if item.status.is_terminal_for_run() { item.finished_at_ms = Some(now_ms()); }
        if let Err(error) = Self::save_result(store, &mut item) {
            // The scheduler fails an item that is marked as running without a worker.
            eprintln!("nola: could not save the result of {}: {error}", item.id);
            return;
        }
        if item.status == WorkItemStatus::Merged { item = self.finish_merge(store, root, item); }
        drop(merging);
        notify_about(store, run, &item);
    }

    fn save_result(store: &Store, item: &mut WorkItem) -> Result<(), String> {
        let mut last = String::new();
        // A busy database must not cost the result of a long task.
        for pause_ms in [0, 200, 1_000, 5_000] {
            std::thread::sleep(Duration::from_millis(pause_ms));
            let mut next = item.clone();
            let saved = store.with_write_tx(|tx| {
                let Some(stored) = tx.get_module_record::<WorkItem>(KIND_ORCHESTRATION_WORK_ITEM, &next.id)? else { return Ok(false) };
                // Never clobber an item that was already discarded, merged, or re-queued as a newer follow-up.
                if matches!(stored.status, WorkItemStatus::Discarded | WorkItemStatus::Merged | WorkItemStatus::Queued | WorkItemStatus::WaitingQuota) {
                    next = stored;
                    return Ok(true);
                }
                // Cancelled in the meantime. Work that already reached the workspace stays merged.
                if stored.status == WorkItemStatus::Cancelled && next.status != WorkItemStatus::Merged {
                    (next.status, next.error, next.finished_at_ms) = (stored.status, stored.error, stored.finished_at_ms);
                }
                put_item(tx, &mut next)?;
                Ok(true)
            });
            match saved {
                Ok(true) => { *item = next; return Ok(()); }
                Ok(false) => return Err("the task was deleted".into()),
                Err(error) => last = error.to_string(),
            }
        }
        Err(last)
    }
}

fn notification_scope(run_id: &str) -> String { format!("orch:{run_id}") }

fn notify(store: &Store, run: &OrchestrationRun, kind: nola_modules::NotificationKind, dedupe_key: String, detail: &str, took: Option<Duration>) {
    let sent = nola_modules::dispatch_notification(store, nola_modules::NotificationCandidate {
        kind, dedupe_key, collapse_key: notification_scope(&run.id), conversation_id: run.conversation_id.clone(),
        run_id: Some(run.id.clone()),
        params: BTreeMap::from([("title".into(), run.title.clone()), ("detail".into(), detail.to_owned())]),
        duration_secs: took.map(|took| took.as_secs() as u32), source_tag: Some("orchestrator".into()),
    }, None);
    if let Err(error) = sent { eprintln!("nola: could not notify about {}: {error}", run.id); }
}

fn notify_about(store: &Store, run: &OrchestrationRun, item: &WorkItem) {
    let kind = match item.status {
        WorkItemStatus::ReadyToMerge => nola_modules::NotificationKind::OrchestrationReadyToMerge,
        WorkItemStatus::Failed => nola_modules::NotificationKind::OrchestrationFailed,
        _ => return settle_notifications(store, &run.id),
    };
    notify(store, run, kind, format!("orch_work:{}:{}:{:?}", item.id, item.started_at_ms.unwrap_or_default(), item.status), &item.title, None);
    settle_notifications(store, &run.id);
}

/// Results that wait to be merged have their own notification.
fn notify_finished(store: &Store, run: &OrchestrationRun, items: &[WorkItem], took: Duration) {
    if items.iter().any(|item| item.status == WorkItemStatus::ReadyToMerge) { return; }
    notify(store, run, nola_modules::NotificationKind::OrchestrationCompleted, format!("orch_run:{}:{}", run.id, run.updated_at_ms), &run.title, Some(took));
}

/// What still waits for a decision decides which notifications stay. Called after every change of an item.
pub(super) fn settle_notifications(store: &Store, run_id: &str) {
    let settled = store.with_read_snapshot(|view| match view.get_module_record::<OrchestrationRun>(KIND_ORCHESTRATION_RUN, run_id)? {
        Some(run) => load_run_items(view, &run),
        // Deleted with its conversation.
        None => Ok(Vec::new()),
    }).and_then(|items| {
        for (kind, status) in [
            (nola_modules::NotificationKind::OrchestrationReadyToMerge, WorkItemStatus::ReadyToMerge),
            (nola_modules::NotificationKind::OrchestrationFailed, WorkItemStatus::Failed),
        ] {
            let mut open: Vec<&WorkItem> = items.iter().filter(|item| item.status == status).collect();
            open.sort_by_key(|item| item.finished_at_ms);
            let open: Vec<&str> = open.iter().map(|item| item.title.as_str()).collect();
            nola_modules::settle_notification(store, kind, &notification_scope(run_id), &open)?;
        }
        Ok(())
    });
    if let Err(error) = settled { eprintln!("nola: could not update the notifications of {run_id}: {error}"); }
}

/// Notifications an earlier version left behind.
pub(super) fn settle_old_notifications(store: &Store) {
    let kinds = [nola_modules::NotificationKind::OrchestrationReadyToMerge, nola_modules::NotificationKind::OrchestrationFailed];
    let scopes: std::collections::BTreeSet<String> = kinds.into_iter()
        .flat_map(|kind| nola_modules::unread_notification_scopes(store, kind).unwrap_or_default()).collect();
    for scope in &scopes {
        if let Some(run_id) = scope.strip_prefix("orch:") { settle_notifications(store, run_id); }
    }
}
