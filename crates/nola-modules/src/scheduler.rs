// SPDX-License-Identifier: Apache-2.0
//! 5-field Cron Expression Evaluator, Unified Web+Core Automation Parser,
//! Execution Stats Persistence, and Background Automation Scheduler.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, TimeZone, Timelike, Utc};
use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
};
use nola_llm::{LlmClient, LlmError};
use nola_store::Store;
use nola_tools::{path_within_workspace, SandboxMode, ToolContext, ToolRegistry};
use nola_types::{
    now_ms, AutomationRecord, FrozenSystemBlock, HostCapabilities, ModelRouteConfig,
    ModelStreamDelta, NormalizedModelResponse, StructuredModelRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::automations_messaging::KIND_AUTOMATION;
use crate::ModulesSuite;

pub const KIND_AUTOMATION_STATS: &str = "automation_stats";

/// Alias so callers using either `ModelRoute` or `ModelRouteConfig` compile cleanly.
pub type ModelRoute = ModelRouteConfig;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRunStats {
    pub id: String,
    pub last_run_ms: Option<i64>,
    pub last_status: String,
    pub success_count: u64,
    pub failed_count: u64,
    pub next_scheduled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub updated_at_ms: i64,
}

/// Evaluate a standard 5-field cron expression (`min hour dom month dow`) against `dt` in any timezone.
pub fn cron_matches_tz<Tz: TimeZone>(expr: &str, dt: DateTime<Tz>) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    field_matches(fields[0], dt.minute(), 0, 59, false)
        && field_matches(fields[1], dt.hour(), 0, 23, false)
        && field_matches(fields[2], dt.day(), 1, 31, false)
        && field_matches(fields[3], dt.month(), 1, 12, false)
        && field_matches(fields[4], dt.weekday().num_days_from_sunday(), 0, 7, true)
}

/// Evaluate a standard 5-field cron expression (`min hour dom month dow`) against UTC `dt`.
pub fn cron_matches(expr: &str, dt: DateTime<Utc>) -> bool {
    cron_matches_tz(expr, dt)
}

/// Check every comma-separated member with the same grammar used by the scheduler.
pub(crate) fn valid_cron_expression(expression: &str) -> bool {
    let mut fields = expression.split_whitespace();
    for (min, max, weekday) in [(0, 59, false), (0, 23, false), (1, 31, false),
                               (1, 12, false), (0, 7, true)] {
        let Some(field) = fields.next() else { return false };
        if !field.split(',').all(|part| (min..=max).any(|value| {
            field_matches(part, value, min, max, weekday)
        })) {
            return false;
        }
    }
    fields.next().is_none()
}

fn field_matches(spec: &str, value: u32, min: u32, max: u32, is_dow: bool) -> bool {
    for raw_part in spec.split(',') {
        let raw_part = raw_part.trim();
        let (base, step) = match raw_part.split_once('/') {
            Some((lhs, rhs)) => {
                let Ok(s) = rhs.parse::<u32>() else {
                    continue;
                };
                if s == 0 {
                    continue;
                }
                (lhs.trim(), Some(s))
            }
            None => (raw_part, None),
        };
        if base == "*" {
            let s = step.unwrap_or(1);
            if value.saturating_sub(min).is_multiple_of(s) {
                return true;
            }
            continue;
        }
        if let Some((a, b)) = base.split_once('-') {
            if let (Ok(lo), Ok(hi)) = (a.parse::<u32>(), b.parse::<u32>()) {
                if lo <= hi && lo >= min && hi <= max {
                    let s = step.unwrap_or(1);
                    let mut cur = lo;
                    while cur <= hi {
                        let norm = if is_dow && cur == 7 { 0 } else { cur };
                        if norm == value {
                            return true;
                        }
                        cur = cur.saturating_add(s);
                    }
                }
            }
            continue;
        }
        if let Ok(exact) = base.parse::<u32>() {
            if exact >= min && exact <= max {
                if let Some(s) = step {
                    let mut cur = exact;
                    while cur <= max {
                        let norm = if is_dow && cur == 7 { 0 } else { cur };
                        if norm == value {
                            return true;
                        }
                        match cur.checked_add(s) {
                            Some(next) => cur = next,
                            None => break,
                        }
                    }
                } else {
                    let norm = if is_dow && exact == 7 { 0 } else { exact };
                    if norm == value {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Derive a standard 5-field cron expression from Web UI `frequency`, `time` (`HH:MM`), and optional `weekday`.
pub fn derive_cron_from_frequency(
    frequency: &str,
    time_str: Option<&str>,
    weekday: Option<&Value>,
) -> String {
    let (hour, minute) = parse_hh_mm(time_str.unwrap_or("09:00"));
    match frequency.trim().to_ascii_lowercase().as_str() {
        "every_5m" | "5m" => "*/5 * * * *".into(),
        "every_15m" | "15m" => "*/15 * * * *".into(),
        "every_30m" | "30m" => "*/30 * * * *".into(),
        "hourly" => format!("{minute} * * * *"),
        "weekdays" => format!("{minute} {hour} * * 1-5"),
        "weekly" => {
            let dow = parse_weekday(weekday).unwrap_or(1);
            format!("{minute} {hour} * * {dow}")
        }
        "monthly" => format!("{minute} {hour} 1 * *"),
        _ => format!("{minute} {hour} * * *"), // default daily
    }
}

fn parse_hh_mm(raw: &str) -> (u32, u32) {
    let trimmed = raw.trim();
    // Accept both "HH:MM" and ISO strings containing "THH:MM"
    let time_part = trimmed
        .split('T')
        .nth(1)
        .unwrap_or(trimmed);
    let mut parts = time_part.split(':');
    let hour = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&h| h <= 23)
        .unwrap_or(9);
    let minute = parts
        .next()
        .and_then(|s| s.chars().take(2).collect::<String>().parse::<u32>().ok())
        .filter(|&m| m <= 59)
        .unwrap_or(0);
    (hour, minute)
}

fn parse_weekday(raw: Option<&Value>) -> Option<u32> {
    let v = raw?;
    if let Some(n) = v.as_u64() {
        // Web weekly weekday uses 1..=7 (Sun=1..Sat=7); map to cron 0..=6 (Sun=0..Sat=6).
        return match n {
            0 => Some(0),
            1..=7 => Some(((n - 1) % 7) as u32),
            _ => None,
        };
    }
    let s = v.as_str()?.trim().to_ascii_lowercase();
    match s.as_str() {
        "0" | "1" | "sun" | "sunday" => Some(0),
        "2" | "mon" | "monday" => Some(1),
        "3" | "tue" | "tuesday" => Some(2),
        "4" | "wed" | "wednesday" => Some(3),
        "5" | "thu" | "thursday" => Some(4),
        "6" | "fri" | "friday" => Some(5),
        "7" | "sat" | "saturday" => Some(6),
        _ => None,
    }
}

/// Parse BOTH canonical `AutomationRecord` AND Web-normalized automation JSON into an `AutomationRecord`.
pub fn parse_automation_value(raw: &Value, default_workspace: &Path) -> Option<AutomationRecord> {
    if let Ok(mut canonical) = serde_json::from_value::<AutomationRecord>(raw.clone()) {
        if canonical.workspace_root.trim().is_empty() {
            canonical.workspace_root = default_workspace.display().to_string();
        }
        if canonical.schedule.split_whitespace().count() != 5 {
            if let Some(freq) = raw.get("frequency").and_then(|v| v.as_str()) {
                canonical.schedule = derive_cron_from_frequency(
                    freq,
                    raw.get("time").and_then(|v| v.as_str()),
                    raw.get("weekday"),
                );
            }
        }
        return Some(canonical);
    }

    let id = raw
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())?
        .to_string();
    let name = raw
        .get("name")
        .or_else(|| raw.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Automation")
        .to_string();
    let prompt = raw
        .get("prompt")
        .or_else(|| raw.get("userPrompt"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let explicit_schedule = raw
        .get("schedule")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.split_whitespace().count() == 5);
    let schedule = match explicit_schedule {
        Some(s) => s.to_string(),
        None => {
            let frequency = raw
                .get("frequency")
                .and_then(|v| v.as_str())
                .unwrap_or("daily");
            derive_cron_from_frequency(
                frequency,
                raw.get("time").and_then(|v| v.as_str()),
                raw.get("weekday"),
            )
        }
    };
    let workspace_root = raw
        .get("workspace_root")
        .or_else(|| raw.get("workspaceRoot"))
        .or_else(|| raw.get("scriptCwd"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| default_workspace.display().to_string());
    let enabled = raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let last_run_ms = raw
        .get("last_run_ms")
        .or_else(|| raw.get("lastRunMs"))
        .and_then(|v| v.as_i64());
    let updated_at_ms = raw
        .get("updated_at_ms")
        .or_else(|| raw.get("updatedAtMs"))
        .and_then(|v| v.as_i64())
        .unwrap_or_default();

    Some(AutomationRecord {
        id,
        name,
        schedule,
        prompt,
        workspace_root,
        enabled,
        last_run_ms,
        updated_at_ms,
    })
}

/// Maximum iterations allowed in `next_scheduled_at_ms_tz` to guarantee termination
/// even under pathological timezones or expressions.
const MAX_SEARCH_ITERATIONS: usize = 600_000;

/// Compute the next timestamp (in ms) matching a 5-field cron expression after `after`
/// evaluated in `after`'s timezone (scanning up to 366 days using calendar-date/hour stepping
/// when month/day/hour do not match).
pub fn next_scheduled_at_ms_tz<Tz: TimeZone>(cron_expr: &str, after: DateTime<Tz>) -> Option<i64> {
    let fields: Vec<&str> = cron_expr.split_whitespace().collect();
    if fields.len() != 5 {
        return None;
    }
    let tz = after.timezone();
    let start = after
        .clone()
        .with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(after)
        + ChronoDuration::minutes(1);
    let end = start.clone() + ChronoDuration::days(366);
    let mut candidate = start;
    let mut iterations = 0usize;
    while candidate < end && iterations < MAX_SEARCH_ITERATIONS {
        iterations += 1;
        if !field_matches(fields[3], candidate.month(), 1, 12, false)
            || !field_matches(fields[2], candidate.day(), 1, 31, false)
            || !field_matches(
                fields[4],
                candidate.weekday().num_days_from_sunday(),
                0,
                7,
                true,
            )
        {
            let Some(next_date) = candidate.date_naive().succ_opt() else {
                break;
            };
            let next_midnight = next_date
                .and_hms_opt(0, 0, 0)
                .expect("00:00:00 is always valid");
            let next_candidate = match tz.from_local_datetime(&next_midnight) {
                chrono::LocalResult::Single(dt) => dt,
                chrono::LocalResult::Ambiguous(earliest, _) => earliest,
                chrono::LocalResult::None => {
                    let next_hour_local = next_date
                        .and_hms_opt(1, 0, 0)
                        .expect("01:00:00 is always valid");
                    tz.from_local_datetime(&next_hour_local)
                        .earliest()
                        .unwrap_or_else(|| candidate.clone() + ChronoDuration::hours(1))
                }
            };
            candidate = if next_candidate > candidate {
                next_candidate
            } else {
                candidate + ChronoDuration::hours(1)
            };
            continue;
        }
        if !field_matches(fields[1], candidate.hour(), 0, 23, false) {
            let next_hour = candidate.clone() + ChronoDuration::hours(1);
            let aligned = next_hour
                .clone()
                .with_minute(0)
                .and_then(|d| d.with_second(0))
                .and_then(|d| d.with_nanosecond(0))
                .unwrap_or_else(|| next_hour.clone());
            candidate = if aligned > candidate {
                aligned
            } else {
                next_hour
            };
            continue;
        }
        if field_matches(fields[0], candidate.minute(), 0, 59, false) {
            return Some(candidate.timestamp_millis());
        }
        candidate = candidate + ChronoDuration::minutes(1);
    }
    None
}

/// Compute the next UTC timestamp (in ms) matching a 5-field cron expression after `after`
/// (scanning up to 366 days using day/hour stepping when month/day/hour do not match).
pub fn next_scheduled_at_ms(cron_expr: &str, after: DateTime<Utc>) -> Option<i64> {
    next_scheduled_at_ms_tz(cron_expr, after)
}

/// Compute the next timestamp (in ms) respecting `should_use_local_timezone(&raw)` when a raw
/// automation record is available.
pub fn next_scheduled_at_ms_for_raw(
    cron_expr: &str,
    after: DateTime<Utc>,
    raw: Option<&Value>,
) -> Option<i64> {
    if raw.is_some_and(should_use_local_timezone) {
        next_scheduled_at_ms_tz(cron_expr, after.with_timezone(&Local))
    } else {
        next_scheduled_at_ms(cron_expr, after)
    }
}

/// Persist run outcome stats into `module_records(kind = "automation_stats")`.
pub fn record_automation_run_stats(
    store: &Store,
    id: &str,
    schedule: &str,
    run_at: DateTime<Utc>,
    success: bool,
    error: Option<&str>,
) -> Result<AutomationRunStats, String> {
    store.with_write_tx(|tx| {
        update_automation_run_stats(tx, id, schedule, run_at, success, error)
    }).map_err(|e| e.to_string())
}

fn update_automation_run_stats(
    tx: &nola_store::StoreTx<'_>,
    id: &str,
    schedule: &str,
    run_at: DateTime<Utc>,
    success: bool,
    error: Option<&str>,
) -> Result<AutomationRunStats, nola_store::StoreError> {
    let mut stats = tx.get_module_record::<AutomationRunStats>(KIND_AUTOMATION_STATS, id)?
        .unwrap_or_else(|| AutomationRunStats {
            id: id.to_string(),
            last_run_ms: None,
            last_status: "idle".into(),
            success_count: 0,
            failed_count: 0,
            next_scheduled_at_ms: None,
            last_error: None,
            updated_at_ms: now_ms(),
        });

    stats.last_run_ms = Some(run_at.timestamp_millis());
    if success {
        stats.last_status = "success".into();
        stats.success_count = stats.success_count.saturating_add(1);
        stats.last_error = None;
    } else {
        stats.last_status = "failed".into();
        stats.failed_count = stats.failed_count.saturating_add(1);
        stats.last_error = error.map(|s| s.chars().take(500).collect());
    }
    let raw_automation = tx.get_module_record::<Value>(KIND_AUTOMATION, id)?;
    stats.next_scheduled_at_ms =
        next_scheduled_at_ms_for_raw(schedule, run_at, raw_automation.as_ref());
    stats.updated_at_ms = now_ms();

    tx.put_module_record(KIND_AUTOMATION_STATS, id, &stats)?;
    Ok(stats)
}

/// Aggregate `(total_success_count, total_failed_count, earliest_next_scheduled_at_ms)`
/// across all persisted `automation_stats` records for `build_dashboard_snapshot`.
pub fn automation_stats_summary(store: &Store) -> (u64, u64, Option<i64>) {
    let stats: Vec<AutomationRunStats> = store
        .list_module_records(KIND_AUTOMATION_STATS)
        .unwrap_or_default();
    let mut success_total = 0u64;
    let mut failed_total = 0u64;
    let mut next_earliest: Option<i64> = None;
    for s in stats {
        success_total = success_total.saturating_add(s.success_count);
        failed_total = failed_total.saturating_add(s.failed_count);
        if let Some(next_ms) = s.next_scheduled_at_ms {
            next_earliest = Some(match next_earliest {
                Some(cur) => cur.min(next_ms),
                None => next_ms,
            });
        }
    }
    (success_total, failed_total, next_earliest)
}

struct LlmClientCaller {
    client: Arc<LlmClient>,
}

impl ModelCaller for LlmClientCaller {
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.client.complete(route, req, stream, on_delta)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &nola_llm::CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.client.complete_cancellable(
            route,
            req,
            &call_params.generation,
            call_params.cancel.clone(),
            stream,
            on_delta,
        )
    }
}

/// Resolves the model route used for one scheduler tick (re-evaluated on every run so
/// config/model changes made after startup take effect).
pub type SchedulerRouteResolver = Arc<dyn Fn() -> Option<ModelRoute> + Send + Sync>;

/// Run one scheduler tick: resolve the route dynamically, then dispatch due automations.
pub fn scheduler_tick(
    suite: &Arc<ModulesSuite>,
    llm: &Option<Arc<LlmClient>>,
    resolver: &SchedulerRouteResolver,
) {
    scheduler_tick_with_cancel(suite, llm, resolver, &Arc::new(AtomicBool::new(false)));
}

/// Run one scheduler tick with cooperative cancellation, spawning due automations in
/// background threads so long-running jobs (>60s) never starve subsequent cron minutes.
pub fn scheduler_tick_with_cancel(
    suite: &Arc<ModulesSuite>,
    llm: &Option<Arc<LlmClient>>,
    resolver: &SchedulerRouteResolver,
    cancel: &Arc<AtomicBool>,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Some(client) = llm else { return };
    let Some(model_route) = resolver() else { return };
    let caller: Arc<dyn ModelCaller> = Arc::new(LlmClientCaller {
        client: Arc::clone(client),
    });
    AutomationScheduler::spawn_due_with_cancel(
        suite,
        caller,
        model_route,
        // The scheduler has no interactive approver. Use explicit host rules at
        // execution time, without trusting project files or inheriting a chat grant.
        EffectivePolicy::load(&suite.workspace_root, suite.user_home.as_deref(), false,
            Some(nola_types::PermissionProfile::Cautious), true),
        Utc::now(),
        Arc::clone(cancel),
    );
}

/// Spawn a clean background daemon thread ticking every 30s until the returned `stop` flag is set.
/// The route is a startup snapshot; prefer [`spawn_background_scheduler_dynamic`].
pub fn spawn_background_scheduler(
    store: Store,
    workspace_root: PathBuf,
    llm: Option<Arc<LlmClient>>,
    route: Option<ModelRoute>,
) -> Arc<AtomicBool> {
    spawn_background_scheduler_dynamic(
        store,
        workspace_root,
        llm,
        Arc::new(move || route.clone()),
    )
}

/// Like [`spawn_background_scheduler`], but resolves the model route on every job run.
pub fn spawn_background_scheduler_dynamic(
    store: Store,
    workspace_root: PathBuf,
    llm: Option<Arc<LlmClient>>,
    resolver: SchedulerRouteResolver,
) -> Arc<AtomicBool> {
    spawn_host_scheduler(
        Arc::new(ModulesSuite::new(store, workspace_root, None)),
        llm,
        resolver,
    )
}

pub fn spawn_host_scheduler(
    suite: Arc<ModulesSuite>,
    llm: Option<Arc<LlmClient>>,
    resolver: SchedulerRouteResolver,
) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let _ = std::thread::Builder::new()
        .name("nola-automation-scheduler".into())
        .spawn(move || {
            while !stop_worker.load(Ordering::Relaxed) {
                scheduler_tick_with_cancel(&suite, &llm, &resolver, &stop_worker);
                // Sleep 30 seconds in 1-second slices so shutdown is responsive.
                for _ in 0..30 {
                    if stop_worker.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    stop
}

/// Evaluates all enabled `AutomationRecord`s (both canonical and Web-normalized)
/// and executes those due at `at`.
pub struct AutomationScheduler;

struct InFlightGuard {
    running_ids: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = self.running_ids.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.key);
    }
}

fn in_flight_registry() -> &'static Arc<Mutex<HashSet<String>>> {
    static RUNNING_IDS: OnceLock<Arc<Mutex<HashSet<String>>>> = OnceLock::new();
    RUNNING_IDS.get_or_init(|| Arc::new(Mutex::new(HashSet::new())))
}

fn try_acquire_in_flight(
    running_ids: &Arc<Mutex<HashSet<String>>>,
    key: String,
) -> Option<InFlightGuard> {
    let mut guard = running_ids.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.insert(key.clone()) {
        return None;
    }
    Some(InFlightGuard {
        running_ids: Arc::clone(running_ids),
        key,
    })
}

fn in_flight_key(suite: &ModulesSuite, automation_id: &str) -> String {
    format!("{}::{automation_id}", suite.workspace_root.display())
}

pub fn should_use_local_timezone(raw: &Value) -> bool {
    if let Some(tz) = raw.get("timezone").and_then(|v| v.as_str()).map(str::trim) {
        if !tz.is_empty() {
            return tz.eq_ignore_ascii_case("local");
        }
    }
    raw.get("frequency").is_some()
        || raw.get("time").is_some()
        || raw.get("userPrompt").is_some()
        || raw.get("actionKind").is_some()
}

fn is_unapproved_script_automation(raw: &Value) -> bool {
    let is_script = ["format", "actionKind", "action_kind"].iter().any(|key| {
        raw.get(key).and_then(Value::as_str).is_some_and(|v| v.eq_ignore_ascii_case("script"))
    });
    if !is_script {
        return false;
    }
    let approved = raw
        .get("scriptApproved")
        .or_else(|| raw.get("script_approved"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    !approved
}

/// A queued occurrence retains exactly the definition and clock tick selected at admission.
#[derive(Clone, Serialize, Deserialize)]
struct ScheduledOccurrence {
    id: String,
    definition: AutomationRecord,
    definition_revision: i64,
    at: DateTime<Utc>,
    workspace: PathBuf,
}

const PENDING_OCCURRENCE: &str = "automation_pending_dispatch";

fn admit_occurrence(
    suite: &ModulesSuite,
    rec: &AutomationRecord,
    at: DateTime<Utc>,
) -> Result<(), nola_store::StoreError> {
    suite.store.with_write_tx(|tx| {
        let Some(mut raw) = tx.get_module_record::<Value>(KIND_AUTOMATION, &rec.id)? else {
            return Ok(());
        };
        let Some(current) = parse_automation_value(&raw, &suite.workspace_root) else {
            return Ok(());
        };
        let tick = at.timestamp_millis();
        if !current.enabled
            || is_unapproved_script_automation(&raw)
            || current != *rec
            || current
                .last_run_ms
                .is_some_and(|last| last.div_euclid(60_000) >= tick.div_euclid(60_000))
        {
            return Ok(());
        }
        // Admitting an unversioned tool-created definition establishes its first
        // canonical revision in the same transaction as the frozen occurrence.
        let revision = raw.get("revision").and_then(Value::as_i64).unwrap_or(1);
        raw["revision"] = Value::from(revision);
        let occurrence = ScheduledOccurrence {
            id: format!("{}:{}", rec.id, tick.div_euclid(60_000)),
            definition: rec.clone(),
            definition_revision: revision,
            at,
            workspace: suite.workspace_root.clone(),
        };
        raw["last_run_ms"] = Value::from(tick);
        if raw.get("lastRunMs").is_some() {
            raw["lastRunMs"] = Value::from(tick);
        }
        tx.put_module_record(KIND_AUTOMATION, &rec.id, &raw)?;
        tx.put_module_record(PENDING_OCCURRENCE, &occurrence.id, &occurrence)
    })
}

/// Move the queued occurrence to its run atomically. A restarted scheduler may dispatch
/// queued work, but a run with unknown external effects must never be replayed blindly.
fn start_occurrence(
    store: &Store,
    occurrence: &ScheduledOccurrence,
) -> Result<bool, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        if !tx.delete_module_record(PENDING_OCCURRENCE, &occurrence.id)? {
            return Ok(false);
        }
        if tx
            .get_module_record::<Value>("automation_run", &occurrence.id)?
            .is_some()
            || tx
                .automation_occurrence(&occurrence.definition.id, &occurrence.id)?
                .is_some()
        {
            return Ok(false);
        }
        let at = occurrence.at.timestamp_millis();
        let session_id = format!("auto_{}", occurrence.id);
        tx.append_event(
            &session_id,
            "chat_user",
            serde_json::json!({"content": occurrence.definition.prompt, "attachments": []}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )?;
        tx.put_module_record(
            "automation_run",
            &occurrence.id,
            &serde_json::json!({
                "id": occurrence.id, "automation_id": occurrence.definition.id,
                "status": "running", "trigger": "scheduled", "scheduled_for_ms": at,
                "created_at_ms": at, "started_at_ms": now_ms(), "updated_at_ms": now_ms(),
                "occurrence_key": occurrence.id, "definition": occurrence.definition,
                "definition_revision": occurrence.definition_revision, "attempt": 1,
                "session_id": session_id,
            }),
        )?;
        Ok(true)
    })
}

fn pending_occurrences(
    suite: &ModulesSuite,
    at: DateTime<Utc>,
) -> Result<Vec<ScheduledOccurrence>, nola_store::StoreError> {
    for rec in AutomationScheduler::find_due(suite, at) {
        admit_occurrence(suite, &rec, at)?;
    }
    let mut queued = suite
        .store
        .list_module_records::<ScheduledOccurrence>(PENDING_OCCURRENCE)?;
    queued.retain(|occurrence| occurrence.workspace == suite.workspace_root);
    queued.sort_by_key(|occurrence| occurrence.at);
    Ok(queued)
}

impl AutomationScheduler {
    pub fn find_due(suite: &ModulesSuite, at: DateTime<Utc>) -> Vec<AutomationRecord> {
        let now = at.timestamp_millis();
        suite
            .list_records::<Value>(KIND_AUTOMATION)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|raw| {
                if is_unapproved_script_automation(&raw) {
                    return None;
                }
                let use_local = should_use_local_timezone(&raw);
                let rec = parse_automation_value(&raw, &suite.workspace_root)?;
                Some((rec, use_local))
            })
            .filter(|(rec, use_local)| {
                if !rec.enabled {
                    return false;
                }
                let matched = if *use_local {
                    cron_matches_tz(&rec.schedule, at.with_timezone(&Local))
                } else {
                    cron_matches(&rec.schedule, at)
                };
                if !matched {
                    return false;
                }
                // Check both record.last_run_ms and persisted automation_stats.last_run_ms
                let stats_last = suite
                    .store
                    .get_module_record::<AutomationRunStats>(KIND_AUTOMATION_STATS, &rec.id)
                    .ok()
                    .flatten()
                    .and_then(|s| s.last_run_ms);
                let effective_last = match (rec.last_run_ms, stats_last) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                };
                // Guard against firing twice in the same UTC minute bucket
                effective_last
                    .map(|last| last.div_euclid(60_000) < now.div_euclid(60_000))
                    .unwrap_or(true)
            })
            .map(|(rec, _)| rec)
            .collect()
    }

    pub fn run_due(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        route: ModelRouteConfig,
        policy: EffectivePolicy,
        at: DateTime<Utc>,
    ) -> Vec<(String, Result<String, String>)> {
        Self::run_due_with_cancel(
            suite,
            caller,
            route,
            policy,
            at,
            Arc::new(AtomicBool::new(false)),
        )
    }

    pub fn run_due_with_cancel(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        route: ModelRouteConfig,
        policy: EffectivePolicy,
        at: DateTime<Utc>,
        cancel: Arc<AtomicBool>,
    ) -> Vec<(String, Result<String, String>)> {
        let due = match pending_occurrences(suite, at) {
            Ok(due) => due,
            Err(e) => return vec![(String::new(), Err(e.to_string()))],
        };
        let mut results = Vec::new();
        let mut runnable: Vec<(ScheduledOccurrence, InFlightGuard)> = Vec::new();
        let running_ids = in_flight_registry();
        for occurrence in due {
            let rec = &occurrence.definition;
            let at = occurrence.at;
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let rec_ws = Path::new(&rec.workspace_root);
            if !path_within_workspace(&suite.workspace_root, rec_ws) {
                let err = format!(
                    "automation workspace '{}' escapes active workspace root",
                    rec.workspace_root
                );
                let _ = record_automation_run_stats(
                    &suite.store,
                    &rec.id,
                    &rec.schedule,
                    at,
                    false,
                    Some(&err),
                );
                let _ = suite.store.delete_module_record(PENDING_OCCURRENCE, &occurrence.id);
                results.push((rec.id.clone(), Err(err)));
                continue;
            }
            let Some(guard) = try_acquire_in_flight(running_ids, in_flight_key(suite, &rec.id))
            else {
                continue;
            };
            runnable.push((occurrence, guard));
        }

        if !runnable.is_empty() {
            let parallel_results: Mutex<Vec<(usize, String, Result<String, String>)>> =
                Mutex::new(Vec::with_capacity(runnable.len()));
            std::thread::scope(|scope| {
                for (idx, (occurrence, guard)) in runnable.into_iter().enumerate() {
                    let caller_c = Arc::clone(&caller);
                    let route_c = route.clone();
                    let policy_c = policy.clone();
                    let cancel_c = Arc::clone(&cancel);
                    let parallel_results_ref = &parallel_results;
                    scope.spawn(move || {
                        let _in_flight = guard;
                        if !matches!(start_occurrence(&suite.store, &occurrence), Ok(true)) { return; }
                        let rec = occurrence.definition;
                        let at = occurrence.at;
                        let outcome = execute_automation_turn(
                            suite,
                            &caller_c,
                            &route_c,
                            &policy_c,
                            &rec,
                            at,
                            cancel_c,
                        );
                        parallel_results_ref
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((idx, rec.id, outcome));
                    });
                }
            });
            let mut completed = parallel_results
                .into_inner()
                .unwrap_or_else(|e| e.into_inner());
            completed.sort_by_key(|(idx, _, _)| *idx);
            results.extend(completed.into_iter().map(|(_, id, outcome)| (id, outcome)));
        }
        results
    }

    /// Dispatch due automations in spawned background threads so long-running jobs never block
    /// the scheduler tick loop. Timestamps are stamped synchronously before spawning to avoid
    /// duplicate triggers on subsequent ticks within the same minute.
    pub fn spawn_due_with_cancel(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        route: ModelRouteConfig,
        policy: EffectivePolicy,
        at: DateTime<Utc>,
        cancel: Arc<AtomicBool>,
    ) -> Vec<std::thread::JoinHandle<()>> {
        let Ok(due) = pending_occurrences(suite, at) else { return Vec::new() };
        let mut handles = Vec::new();
        let running_ids = in_flight_registry();
        for occurrence in due {
            let rec = &occurrence.definition;
            let at = occurrence.at;
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let rec_ws = Path::new(&rec.workspace_root);
            if !path_within_workspace(&suite.workspace_root, rec_ws) {
                let err = format!(
                    "automation workspace '{}' escapes active workspace root",
                    rec.workspace_root
                );
                let _ = record_automation_run_stats(
                    &suite.store,
                    &rec.id,
                    &rec.schedule,
                    at,
                    false,
                    Some(&err),
                );
                let _ = suite.store.delete_module_record(PENDING_OCCURRENCE, &occurrence.id);
                continue;
            }
            let Some(guard) = try_acquire_in_flight(running_ids, in_flight_key(suite, &rec.id))
            else {
                continue;
            };


            let suite_c = Arc::clone(suite);
            let caller_c = Arc::clone(&caller);
            let route_c = route.clone();
            let policy_c = policy.clone();
            let cancel_c = Arc::clone(&cancel);
            if let Ok(handle) = std::thread::Builder::new()
                .name(format!("nola-automation-{}", rec.id))
                .spawn(move || {
                    let _in_flight = guard;
                    if !matches!(start_occurrence(&suite_c.store, &occurrence), Ok(true)) { return; }
                    let rec = occurrence.definition;
                    let _ = execute_automation_turn(
                        &suite_c,
                        &caller_c,
                        &route_c,
                        &policy_c,
                        &rec,
                        at,
                        cancel_c,
                    );
                })
            {
                handles.push(handle);
            }
        }
        handles
    }
}

fn execute_automation_turn(
    suite: &Arc<ModulesSuite>,
    caller: &Arc<dyn ModelCaller>,
    route: &ModelRouteConfig,
    policy: &EffectivePolicy,
    rec: &AutomationRecord,
    at: DateTime<Utc>,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    let rec_ws = Path::new(&rec.workspace_root);
    let mut registry = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut registry);
    let engine = AgentEngine::new(suite.store.clone(), Arc::new(registry), Arc::clone(caller));
    let mut ctx = ToolContext::new(rec_ws);
    ctx.permission_profile = policy.profile;
    ctx.network_allowed = policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.cancel = Some(Arc::clone(&cancel));

    let hooks = HookRunner::load(
        rec_ws,
        suite.user_home.as_deref(),
        policy.workspace_trusted,
    );
    let occurrence_id = format!("{}:{}", rec.id, at.timestamp_millis().div_euclid(60_000));
    // A scheduled run has no person available to approve a pending action. Preserve
    // the model's explanation, but do not publish the run as a completed delivery.
    let approval_needed = Arc::new(AtomicBool::new(false));
    let approval_signal = Arc::clone(&approval_needed);
    let cfg = AgentRunConfig {
        session_id: Some(format!("auto_{occurrence_id}")),
        resume: false,
        route: route.clone(),
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "automation".into(),
            text: format!(
                "The scheduler has fired an existing automation named '{}'. This is its due execution. \
                 Carry out the saved work now and report observable results. Scheduling and deferral \
                 instructions in its original setup request have already been fulfilled. Do not recreate \
                 or reschedule this automation.",
                rec.name
            ),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: policy.network_allowed,
        },
        policy: policy.clone(),
        hooks,
        approval: Some(Arc::new(move |_, _, _| {
            approval_signal.store(true, Ordering::Relaxed);
            false
        })),
        max_steps: 24,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel,
        auto_recall_memory: true,
        inbox: None,
    };
    let outcome = engine
        .run(&ctx, &rec.prompt, cfg, |_| {})
        .map_err(|e| e.to_string())
        .and_then(|r| {
            if r.cancelled { return Err("cancelled".to_owned()); }
            if let Some(reason) = r.stop_reason { return Err(reason); }
            if approval_needed.load(Ordering::Relaxed) {
                return Err(if r.final_text.trim().is_empty() {
                    "approval_required".into()
                } else {
                    r.final_text
                });
            }
            Ok(r.final_text)
        });
    suite.store.with_write_tx(|tx| {
        let Some(mut run) = tx.get_module_record::<Value>("automation_run", &occurrence_id)? else { return Ok(()); };
        if run["status"] != "running" { return Ok(()); }
        let finished = Utc::now();
        let finished_iso = finished.to_rfc3339();
        let (status, summary) = match &outcome {
            Ok(text) => ("answered", text.as_str()),
            Err(reason) => ("failed", reason.as_str()),
        };
        run["status"] = Value::from(if outcome.is_ok() { "succeeded" } else { "failed" });
        run["finished_at_ms"] = Value::from(finished.timestamp_millis());
        run["updated_at_ms"] = run["finished_at_ms"].clone();
        tx.put_module_record("automation_run", &occurrence_id, &run)?;

        let mut definition = tx.get_module_record::<Value>(KIND_AUTOMATION, &rec.id)?;
        let source = definition.as_ref();
        let mut result = serde_json::json!({
            "resultId": occurrence_id, "sourceId": rec.id, "sourceName": rec.name,
            "sourceUrl": source.and_then(|v| v["url"].as_str()).unwrap_or(""),
            "sourceFormat": source.and_then(|v| v["format"].as_str()).unwrap_or("agent"),
            "conversationId": run["session_id"], "runId": occurrence_id,
            "status": status, "scheduledAt": at.to_rfc3339(), "createdAt": finished_iso,
            "fetchedAt": finished_iso, "previewText": summary.chars().take(240).collect::<String>(),
            "llmSummaryText": summary, "ackCount": 0, "expired": false, "events": []
        });
        if approval_needed.load(Ordering::Relaxed) {
            result["failureCode"] = Value::from("approval_required");
        }
        if outcome.is_err() { result["failureReason"] = Value::from(summary); }
        tx.put_module_record("automation_result", &occurrence_id, &result)?;
        if let Some(ref mut definition) = definition {
            definition["latestResult"] = serde_json::json!({
                "resultId": occurrence_id, "status": status, "createdAt": finished_iso
            });
            tx.put_module_record(KIND_AUTOMATION, &rec.id, definition)?;
        }
        update_automation_run_stats(tx, &rec.id, &rec.schedule, at, outcome.is_ok(),
                                    outcome.as_ref().err().map(String::as_str))?;
        Ok(())
    }).map_err(|e| e.to_string())?;

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scheduler_parses_web_normalized_automations_and_tracks_stats() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

        // Save a Web-normalized automation record (no `schedule`, uses `userPrompt`, `frequency`, `time`)
        store
            .put_module_record(
                KIND_AUTOMATION,
                "web-auto-1",
                &json!({
                    "id": "web-auto-1",
                    "name": "Morning Digest",
                    "userPrompt": "Summarize overnight CI status",
                    "frequency": "daily",
                    "time": "09:30",
                    "timezone": "UTC",
                    "enabled": true
                }),
            )
            .unwrap();

        let at_due = DateTime::parse_from_rfc3339("2026-11-25T09:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let at_other = DateTime::parse_from_rfc3339("2026-11-25T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let due = AutomationScheduler::find_due(&suite, at_due);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "web-auto-1");
        assert_eq!(due[0].schedule, "30 9 * * *");
        assert_eq!(due[0].prompt, "Summarize overnight CI status");

        let not_due = AutomationScheduler::find_due(&suite, at_other);
        assert!(not_due.is_empty());

        // Record stats and verify aggregation + duplicate-fire prevention
        record_automation_run_stats(&store, "web-auto-1", "30 9 * * *", at_due, true, None)
            .unwrap();
        record_automation_run_stats(
            &store,
            "web-auto-2",
            "0 * * * *",
            at_due,
            false,
            Some("timeout"),
        )
        .unwrap();

        let (succ, fail, next_ms) = automation_stats_summary(&store);
        assert_eq!(succ, 1);
        assert_eq!(fail, 1);
        assert!(next_ms.is_some());

        // Same minute must not double-fire now that stats recorded last_run_ms
        let due_again = AutomationScheduler::find_due(&suite, at_due);
        assert!(due_again.is_empty());

        // Background scheduler stops cleanly when signaled
        let stop = spawn_background_scheduler(store, dir.path().to_path_buf(), None, None);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn scheduler_minute_bucket_366d_next_and_raw_patch_preserve_web_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

        store
            .put_module_record(
                KIND_AUTOMATION,
                "web-preserve",
                &json!({
                    "id": "web-preserve",
                    "name": "Yearly Report",
                    "userPrompt": "Run yearly summary",
                    "frequency": "monthly",
                    "time": "09:00",
                    "customWebField": "keep_me",
                    "enabled": true
                }),
            )
            .unwrap();

        let rec = parse_automation_value(
            &store
                .get_module_record::<Value>(KIND_AUTOMATION, "web-preserve")
                .unwrap()
                .unwrap(),
            dir.path(),
        )
        .unwrap();
        let at = DateTime::from_timestamp_millis(1_700_000_000_000).unwrap();
        admit_occurrence(&suite, &rec, at).unwrap();
        admit_occurrence(&suite, &rec, at).unwrap();
        let queued = suite.store.list_module_records::<ScheduledOccurrence>(PENDING_OCCURRENCE).unwrap();
        assert_eq!(queued.len(), 1);
        assert!(start_occurrence(&suite.store, &queued[0]).unwrap());
        assert!(!start_occurrence(&suite.store, &queued[0]).unwrap());
        let patched: Value = store
            .get_module_record(KIND_AUTOMATION, "web-preserve")
            .unwrap()
            .unwrap();
        assert_eq!(patched["customWebField"], "keep_me");
        assert_eq!(patched["userPrompt"], "Run yearly summary");
        assert_eq!(patched["last_run_ms"], 1_700_000_000_000i64);

        // Yearly cron (>8 days away) is found within 366 days!
        let jan2 = DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next_jan1 = next_scheduled_at_ms("0 9 1 1 *", jan2);
        assert!(next_jan1.is_some());
        let dt = DateTime::from_timestamp_millis(next_jan1.unwrap()).unwrap();
        assert_eq!((dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute()), (2027, 1, 1, 9, 0));
    }

    #[test]
    fn scheduler_tick_resolves_route_dynamically_on_each_run() {
        use std::sync::atomic::AtomicUsize;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store, dir.path().to_path_buf(), None));
        let llm = LlmClient::new(1).ok().map(Arc::new);
        assert!(llm.is_some());
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let resolver: SchedulerRouteResolver = Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            None
        });
        scheduler_tick(&suite, &llm, &resolver);
        scheduler_tick(&suite, &llm, &resolver);
        scheduler_tick(&suite, &llm, &resolver);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        // Without an LLM client the resolver is not consulted.
        scheduler_tick(&suite, &None, &resolver);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn scheduler_web_weekly_weekday_local_tz_and_unapproved_script_guard() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

        // Web sends Sun=1..Sat=7 -> must map to cron Sun=0..Sat=6
        assert_eq!(
            derive_cron_from_frequency("weekly", Some("08:15"), Some(&json!(1))),
            "15 8 * * 0"
        );
        assert_eq!(
            derive_cron_from_frequency("weekly", Some("08:15"), Some(&json!(2))),
            "15 8 * * 1"
        );
        assert_eq!(
            derive_cron_from_frequency("weekly", Some("08:15"), Some(&json!(7))),
            "15 8 * * 6"
        );

        // Local timezone evaluation for Web automations with timezone="local" or omitted
        let at_utc = DateTime::parse_from_rfc3339("2026-11-29T12:34:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let at_local = at_utc.with_timezone(&Local);
        let local_hhmm = format!("{:02}:{:02}", at_local.hour(), at_local.minute());
        let local_web_weekday = at_local.weekday().num_days_from_sunday() + 1; // Sun=1..Sat=7

        store
            .put_module_record(
                KIND_AUTOMATION,
                "web-local-weekly",
                &json!({
                    "id": "web-local-weekly",
                    "name": "Local Weekly",
                    "userPrompt": "Weekly local check",
                    "frequency": "weekly",
                    "time": local_hhmm,
                    "weekday": local_web_weekday,
                    "timezone": "local",
                    "enabled": true
                }),
            )
            .unwrap();

        // Unapproved script automation MUST be skipped even when schedule matches
        store
            .put_module_record(
                KIND_AUTOMATION,
                "web-script-unapproved",
                &json!({
                    "id": "web-script-unapproved",
                    "name": "Unapproved Script",
                    "format": "script",
                    "scriptApproved": false,
                    "schedule": "* * * * *",
                    "timezone": "UTC",
                    "enabled": true
                }),
            )
            .unwrap();

        // Approved script automation IS eligible
        store
            .put_module_record(
                KIND_AUTOMATION,
                "web-script-approved",
                &json!({
                    "id": "web-script-approved",
                    "name": "Approved Script",
                    "actionKind": "script",
                    "scriptApproved": true,
                    "schedule": "* * * * *",
                    "timezone": "UTC",
                    "enabled": true
                }),
            )
            .unwrap();

        let due = AutomationScheduler::find_due(&suite, at_utc);
        let due_ids: Vec<&str> = due.iter().map(|r| r.id.as_str()).collect();
        assert!(due_ids.contains(&"web-local-weekly"), "local weekly should be due: {due_ids:?}");
        assert!(!due_ids.contains(&"web-script-unapproved"), "unapproved script must be skipped");
        assert!(due_ids.contains(&"web-script-approved"), "approved script should be due");
    }

    #[test]
    fn scheduler_runs_due_concurrently_and_deduplicates_in_flight_automations() {
        use nola_types::{ModelCapabilities, ModelProtocol, ModelStopReason, TokenUsage};
        use std::sync::atomic::AtomicUsize;
        use std::sync::Condvar;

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

        struct GateModelCaller {
            calls: AtomicUsize,
            arrived: Mutex<usize>,
            arrived_cv: Condvar,
            release: Mutex<bool>,
            release_cv: Condvar,
            require_concurrent: usize,
        }

        impl GateModelCaller {
            fn new(require_concurrent: usize) -> Self {
                Self {
                    calls: AtomicUsize::new(0),
                    arrived: Mutex::new(0),
                    arrived_cv: Condvar::new(),
                    release: Mutex::new(false),
                    release_cv: Condvar::new(),
                    require_concurrent,
                }
            }

            fn wait_until_arrived(&self, target: usize, timeout: Duration) -> bool {
                let mut g = self.arrived.lock().unwrap();
                let deadline = std::time::Instant::now() + timeout;
                while *g < target {
                    let rem = deadline.saturating_duration_since(std::time::Instant::now());
                    if rem.is_zero() {
                        return false;
                    }
                    let (ng, _) = self.arrived_cv.wait_timeout(g, rem).unwrap();
                    g = ng;
                }
                true
            }

            fn release_all(&self) {
                let mut g = self.release.lock().unwrap();
                *g = true;
                self.release_cv.notify_all();
            }
        }

        impl ModelCaller for GateModelCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                _req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                {
                    let mut g = self.arrived.lock().unwrap();
                    *g += 1;
                    self.arrived_cv.notify_all();
                    if self.require_concurrent > 1 {
                        let deadline = std::time::Instant::now() + Duration::from_secs(3);
                        while *g < self.require_concurrent {
                            let rem = deadline.saturating_duration_since(std::time::Instant::now());
                            if rem.is_zero() {
                                return Err(LlmError::Status {
                                    status: 500,
                                    body: "head-of-line blocked: second automation did not start concurrently".into(),
                                });
                            }
                            let (ng, _) = self.arrived_cv.wait_timeout(g, rem).unwrap();
                            g = ng;
                        }
                    }
                }
                if self.require_concurrent == 0 {
                    let mut rel = self.release.lock().unwrap();
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    while !*rel {
                        let rem = deadline.saturating_duration_since(std::time::Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (ng, _) = self.release_cv.wait_timeout(rel, rem).unwrap();
                        rel = ng;
                    }
                }
                Ok(NormalizedModelResponse {
                    response_id: Some("r_mock".into()),
                    response_model: Some("mock-model".into()),
                    content: "ok".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    usage: TokenUsage::default(),
                    stop_reason: ModelStopReason::Stop,
                    continuation: None,
                })
            }
        }

        // Part 1: run_due_with_cancel executes multiple due automations concurrently (non-HOL)
        let dir1 = tempfile::tempdir().unwrap();
        let store1 = Store::open_in_memory().unwrap();
        let suite1 = Arc::new(ModulesSuite::new(store1.clone(), dir1.path().to_path_buf(), None));
        for id in ["auto-par-1", "auto-par-2"] {
            store1
                .put_module_record(
                    KIND_AUTOMATION,
                    id,
                    &json!({
                        "id": id,
                        "name": id,
                        "prompt": "ping",
                        "schedule": "* * * * *",
                        "workspace_root": dir1.path().display().to_string(),
                        "enabled": true,
                        "created_at_ms": 1,
                        "updated_at_ms": 1
                    }),
                )
                .unwrap();
        }
        let par_caller = Arc::new(GateModelCaller::new(2));
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let par_results = AutomationScheduler::run_due_with_cancel(
            &suite1,
            par_caller.clone(),
            test_route(),
            EffectivePolicy::default(),
            t0,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(par_results.len(), 2);
        for (id, outcome) in &par_results {
            assert!(outcome.is_ok(), "automation {id} failed: {outcome:?}");
            let action = store1.get_module_record::<Value>(KIND_AUTOMATION, id).unwrap().unwrap();
            let result_id = action["latestResult"]["resultId"].as_str().unwrap();
            let result = store1.get_module_record::<Value>("automation_result", result_id).unwrap().unwrap();
            assert_eq!(result["status"], "answered");
            assert_eq!(result["llmSummaryText"], "ok");
            assert_eq!(result["sourceId"], id.as_str());
        }
        assert_eq!(par_caller.calls.load(Ordering::SeqCst), 2);

        // Part 2: spawn_due_with_cancel and run_due_with_cancel skip in-flight automation IDs
        let dir2 = tempfile::tempdir().unwrap();
        let store2 = Store::open_in_memory().unwrap();
        let suite2 = Arc::new(ModulesSuite::new(store2.clone(), dir2.path().to_path_buf(), None));
        store2
            .put_module_record(
                KIND_AUTOMATION,
                "auto-slow",
                &json!({
                    "id": "auto-slow",
                    "name": "Slow Job",
                    "prompt": "run slow",
                    "schedule": "* * * * *",
                    "workspace_root": dir2.path().display().to_string(),
                    "enabled": true,
                    "created_at_ms": 1,
                    "updated_at_ms": 1
                }),
            )
            .unwrap();
        let slow_caller = Arc::new(GateModelCaller::new(0));
        let t1 = t0 + ChronoDuration::minutes(1);
        let t2 = t0 + ChronoDuration::minutes(2);
        let t3 = t0 + ChronoDuration::minutes(3);
        let t4 = t0 + ChronoDuration::minutes(4);

        let handles = AutomationScheduler::spawn_due_with_cancel(
            &suite2,
            slow_caller.clone(),
            test_route(),
            EffectivePolicy::default(),
            t1,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(handles.len(), 1);
        assert!(
            slow_caller.wait_until_arrived(1, Duration::from_secs(3)),
            "slow automation did not enter ModelCaller"
        );

        // Overlapping tick in next minute must be skipped by both spawn_due_with_cancel and run_due_with_cancel
        let dup_handles = AutomationScheduler::spawn_due_with_cancel(
            &suite2,
            slow_caller.clone(),
            test_route(),
            EffectivePolicy::default(),
            t2,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(dup_handles.is_empty(), "in-flight automation must not be spawned twice");

        let dup_results = AutomationScheduler::run_due_with_cancel(
            &suite2,
            slow_caller.clone(),
            test_route(),
            EffectivePolicy::default(),
            t3,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(dup_results.is_empty(), "in-flight automation must be skipped by run_due_with_cancel");
        assert_eq!(slow_caller.calls.load(Ordering::SeqCst), 1);

        // Release in-flight job and join; RAII guard must clear the ID so next minute runs cleanly
        slow_caller.release_all();
        for h in handles {
            h.join().unwrap();
        }
        let after_results = AutomationScheduler::run_due_with_cancel(
            &suite2,
            slow_caller.clone(),
            test_route(),
            EffectivePolicy::default(),
            t4,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(after_results.len(), 1);
        assert!(after_results[0].1.is_ok());
        assert_eq!(slow_caller.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn next_scheduled_at_ms_tz_handles_dst_fallback_and_spring_forward() {
        use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime};

        /// Deterministic `America/New_York` 2026 timezone:
        /// - Spring forward: 2026-03-08 02:00 EST (-05:00) -> 03:00 EDT (-04:00) [07:00 UTC]
        /// - Fall back:      2026-11-01 02:00 EDT (-04:00) -> 01:00 EST (-05:00) [06:00 UTC]
        #[derive(Clone, Copy, Debug)]
        struct AmericaNewYork2026;

        impl AmericaNewYork2026 {
            fn est() -> FixedOffset {
                FixedOffset::west_opt(5 * 3600).unwrap()
            }
            fn edt() -> FixedOffset {
                FixedOffset::west_opt(4 * 3600).unwrap()
            }
            fn spring_utc() -> NaiveDateTime {
                NaiveDate::from_ymd_opt(2026, 3, 8)
                    .unwrap()
                    .and_hms_opt(7, 0, 0)
                    .unwrap()
            }
            fn fallback_utc() -> NaiveDateTime {
                NaiveDate::from_ymd_opt(2026, 11, 1)
                    .unwrap()
                    .and_hms_opt(6, 0, 0)
                    .unwrap()
            }
        }

        impl TimeZone for AmericaNewYork2026 {
            type Offset = FixedOffset;

            fn from_offset(_offset: &Self::Offset) -> Self {
                Self
            }

            fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
                self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
            }

            fn offset_from_local_datetime(
                &self,
                local: &NaiveDateTime,
            ) -> LocalResult<Self::Offset> {
                let spring_start = NaiveDate::from_ymd_opt(2026, 3, 8)
                    .unwrap()
                    .and_hms_opt(2, 0, 0)
                    .unwrap();
                let spring_end = NaiveDate::from_ymd_opt(2026, 3, 8)
                    .unwrap()
                    .and_hms_opt(3, 0, 0)
                    .unwrap();
                let fall_start = NaiveDate::from_ymd_opt(2026, 11, 1)
                    .unwrap()
                    .and_hms_opt(1, 0, 0)
                    .unwrap();
                let fall_end = NaiveDate::from_ymd_opt(2026, 11, 1)
                    .unwrap()
                    .and_hms_opt(2, 0, 0)
                    .unwrap();

                if *local >= spring_start && *local < spring_end {
                    LocalResult::None
                } else if *local >= fall_start && *local < fall_end {
                    LocalResult::Ambiguous(Self::edt(), Self::est())
                } else if *local < spring_start || *local >= fall_end {
                    LocalResult::Single(Self::est())
                } else {
                    LocalResult::Single(Self::edt())
                }
            }

            fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
                self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
            }

            fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
                if *utc >= Self::spring_utc() && *utc < Self::fallback_utc() {
                    Self::edt()
                } else {
                    Self::est()
                }
            }
        }

        // 1. 25-hour DST fall-back day (2026-11-01): previously infinite-looped when stepping
        // from 00:30 EDT to the next day (2026-11-02) because +24h landed on 2026-11-01 23:30 EST.
        let fallback_after = AmericaNewYork2026
            .with_ymd_and_hms(2026, 11, 1, 0, 30, 0)
            .single()
            .unwrap();
        let next_fallback = next_scheduled_at_ms_tz("0 9 2 11 *", fallback_after)
            .expect("must terminate and find 2026-11-02 09:00 EST");
        let expected_fallback = AmericaNewYork2026
            .with_ymd_and_hms(2026, 11, 2, 9, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(next_fallback, expected_fallback);

        // 2. 23-hour DST spring-forward day (2026-03-08): previously skipped 2026-03-08 when
        // stepping from 2026-03-07 23:30 EST because +24h landed on 2026-03-09 00:30 EDT.
        let spring_after = AmericaNewYork2026
            .with_ymd_and_hms(2026, 3, 7, 23, 30, 0)
            .single()
            .unwrap();
        let next_spring = next_scheduled_at_ms_tz("0 9 8 3 *", spring_after)
            .expect("must not skip 2026-03-08");
        let expected_spring = AmericaNewYork2026
            .with_ymd_and_hms(2026, 3, 8, 9, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(next_spring, expected_spring);
    }
}
