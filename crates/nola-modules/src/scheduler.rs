// SPDX-License-Identifier: AGPL-3.0-only
//! 5-field Cron Expression Evaluator, Unified Web+Core Automation Parser,
//! Execution Stats Persistence, and Background Automation Scheduler.

mod zone;
pub use zone::ScheduleZone;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Timelike, Utc};
use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, ModelCaller,
};
use nola_llm::{LlmClient, LlmError};
use nola_store::{Store, Vault};
use nola_tools::{path_within_workspace, SandboxMode, ToolContext, ToolHandler};
use nola_types::{
    now_ms, AutomationRecord, FrozenSystemBlock, HostCapabilities, MessagingChannel,
    ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse, StructuredModelRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::automations_messaging::{
    resolve_channel_secret, send_channel_message, KIND_AUTOMATION, KIND_MESSAGING,
};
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
pub fn valid_cron_syntax(expression: &str) -> bool {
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

/// Reject unreachable new schedules. On read, preserve older syntactically valid
/// expressions so that an impossible date never silently becomes a daily job.
pub fn valid_cron_expression(expression: &str) -> bool {
    if !valid_cron_syntax(expression) {
        return false;
    }
    // Every valid month/day (including February 29) occurs on every weekday
    // over a Gregorian cycle. A leap year therefore covers all reachable pairs.
    let mut calendar = expression.split_whitespace().skip(2);
    let (Some(day), Some(month)) = (calendar.next(), calendar.next()) else {
        return false;
    };
    (1..=12).any(|m| {
        field_matches(month, m, 1, 12, false)
            && (1..=31).any(|d| {
                chrono::NaiveDate::from_ymd_opt(2000, m, d).is_some()
                    && field_matches(day, d, 1, 31, false)
            })
    })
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
        "manual" | "on_demand" | "webhook" | "once" | "custom_cron" | "cron" => String::new(),
        "every_1m" | "1m" => "* * * * *".into(),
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
    let a = crate::tool_helpers::Args(raw);
    if let Ok(mut canonical) = serde_json::from_value::<AutomationRecord>(raw.clone()) {
        if canonical.workspace_root.trim().is_empty() {
            canonical.workspace_root = default_workspace.display().to_string();
        }
        if a.str("frequency").is_some_and(|f| {
            matches!(f.trim().to_ascii_lowercase().as_str(), "manual" | "on_demand" | "webhook")
        }) {
            canonical.schedule.clear();
        } else if canonical.schedule.split_whitespace().count() != 5 {
            if let Some(freq) = a.str("frequency") {
                canonical.schedule = a.str_trimmed("cron").map(str::to_owned).unwrap_or_else(|| {
                    derive_cron_from_frequency(freq, a.str("time"), raw.get("weekday"))
                });
            }
        }
        return Some(canonical);
    }

    let id = a.str_trimmed("id")?.to_string();
    let freq_norm = a.str_or("frequency", "daily").trim().to_ascii_lowercase();
    let schedule = if matches!(freq_norm.as_str(), "manual" | "on_demand" | "webhook") {
        String::new()
    } else {
        a.str_any_trimmed(&["cron", "schedule"])
            .filter(|s| valid_cron_syntax(s))
            .map(str::to_string)
            .unwrap_or_else(|| {
                derive_cron_from_frequency(&freq_norm, a.str("time"), raw.get("weekday"))
            })
    };
    let workspace_root = a
        .str_any_trimmed(&["workspace_root", "workspaceRoot"])
        .or_else(|| raw.pointer("/executionSpec/spec/execution_scope/root")?.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| default_workspace.display().to_string());
    let i64_any = |keys: &[&str]| keys.iter().find_map(|k| raw.get(*k).and_then(Value::as_i64));

    Some(AutomationRecord {
        id,
        name: a.str_any(&["name", "title"]).unwrap_or("Automation").to_string(),
        schedule,
        prompt: a.str_any(&["prompt", "userPrompt"]).unwrap_or("").to_string(),
        workspace_root,
        enabled: a.bool("enabled", true),
        last_run_ms: i64_any(&["last_run_ms", "lastRunMs"]),
        updated_at_ms: i64_any(&["updated_at_ms", "updatedAtMs"]).unwrap_or_default(),
    })
}

/// Maximum iterations allowed in `next_scheduled_at_ms_tz` to guarantee termination
/// even under pathological timezones or expressions.
const MAX_SEARCH_ITERATIONS: usize = 600_000;

/// Compute the next timestamp (in ms) matching a 5-field cron expression after `after`
/// evaluated in the supplied timezone. A full Gregorian cycle covers sparse
/// combinations such as February 29 restricted to a specific weekday.
pub fn next_scheduled_at_ms_tz<Tz: TimeZone>(cron_expr: &str, after: DateTime<Tz>) -> Option<i64> {
    let fields: Vec<&str> = cron_expr.split_whitespace().collect();
    if !valid_cron_expression(cron_expr) {
        return None;
    }
    let tz = after.timezone();
    // Round on the absolute timeline. Rebuilding local components inside a
    // repeated DST hour can lose the fold and retain stray seconds.
    let minute = after.timestamp().div_euclid(60).checked_add(1)?;
    let start = tz.timestamp_opt(minute.checked_mul(60)?, 0).single()?;
    let end = start.clone().checked_add_signed(ChronoDuration::days(146_098));
    let mut candidate = start;
    let mut iterations = 0usize;
    while iterations < MAX_SEARCH_ITERATIONS && end.as_ref().is_none_or(|limit| &candidate < limit) {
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
                        .or_else(|| candidate.clone().checked_add_signed(ChronoDuration::hours(1)))?
                }
            };
            candidate = if next_candidate > candidate {
                next_candidate
            } else {
                candidate.checked_add_signed(ChronoDuration::hours(1))?
            };
            continue;
        }
        if !field_matches(fields[1], candidate.hour(), 0, 23, false) {
            let delta = 60 - i64::from(candidate.minute());
            candidate = candidate.checked_add_signed(ChronoDuration::minutes(delta))?;
            continue;
        }
        if field_matches(fields[0], candidate.minute(), 0, 59, false) {
            return Some(candidate.timestamp_millis());
        }
        candidate = candidate.checked_add_signed(ChronoDuration::minutes(1))?;
    }
    None
}

/// Compute the next UTC timestamp (in ms) matching a 5-field cron expression after `after`
/// using calendar stepping across sparse schedules.
pub fn next_scheduled_at_ms(cron_expr: &str, after: DateTime<Utc>) -> Option<i64> {
    next_scheduled_at_ms_tz(cron_expr, after)
}

/// Compute the next timestamp (in ms) respecting `should_use_local_timezone(&raw)` when a raw
/// automation record is available. Returns `None` when disabled, or for one-shot automations
/// returns `run_at_ms` directly if in the future (never wrapping to the next year).
pub fn next_scheduled_at_ms_for_raw(
    cron_expr: &str,
    after: DateTime<Utc>,
    raw: Option<&Value>,
) -> Option<i64> {
    if let Some(raw_val) = raw {
        if raw_val.get("enabled").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        let is_one_shot = raw_val.get("one_shot").and_then(Value::as_bool).unwrap_or(false)
            || raw_val.get("oneShot").and_then(Value::as_bool).unwrap_or(false);
        if is_one_shot {
            let target_ms = raw_val
                .get("run_at_ms")
                .or_else(|| raw_val.get("runAtMs"))
                .and_then(Value::as_i64)?;
            let after_ms = after.timestamp_millis();
            return (target_ms > after_ms).then_some(target_ms);
        }
    }
    raw.map(ScheduleZone::for_record)
        .unwrap_or(ScheduleZone::Named(chrono_tz::UTC))
        .next(cron_expr, after.timestamp_millis())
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

/// A run can finish after another client edited or deleted its definition.
/// Persist the receipt, but never replace the definition with the run's old snapshot.
pub fn save_automation_result(
    tx: &nola_store::StoreTx<'_>,
    id: &str,
    result: &Value,
    schedule: &str,
    at: DateTime<Utc>,
    error: Option<&str>,
) -> Result<(), nola_store::StoreError> {
    let key = result["resultId"].as_str().ok_or_else(|| nola_store::StoreError::Other("missing result id".into()))?;
    tx.put_module_record("automation_result", key, result)?;
    if let Some(mut live) = tx.get_module_record::<Value>(KIND_AUTOMATION, id)? {
        live["latestResult"] = serde_json::json!({
            "resultId": key,
            "status": result["status"],
            "createdAt": result["createdAt"],
            "conversationId": result["conversationId"],
            "runId": result["runId"],
        });
        tx.put_module_record(KIND_AUTOMATION, id, &live)?;
        update_automation_run_stats(tx, id, schedule, at, error.is_none(), error)?;
    }
    Ok(())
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
    let llm_route: Option<(Arc<dyn ModelCaller>, ModelRouteConfig)> =
        llm.as_ref().and_then(|client| {
            resolver().map(|model_route| {
                let caller: Arc<dyn ModelCaller> = Arc::new(LlmClientCaller {
                    client: Arc::clone(client),
                });
                (caller, model_route)
            })
        });
    AutomationScheduler::spawn_due_with_optional_llm(
        suite,
        llm_route,
        // The scheduler has no interactive approver. Use explicit host rules at
        // execution time, without trusting project files or inheriting a chat grant.
        EffectivePolicy::load(
            &suite.workspace_root,
            suite.user_home.as_deref(),
            false,
            Some(nola_types::PermissionProfile::Cautious),
            true,
        ),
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

pub fn authorized(raw: &Value) -> bool {
    raw["authorizationApproved"] == true
        && (automation_format_from_raw(Some(raw)) != "script" || raw["scriptApproved"] == true)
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
            || !authorized(&raw)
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
        let Some(live) = tx.get_module_record::<Value>(KIND_AUTOMATION, &occurrence.definition.id)? else {
            return Ok(false);
        };
        if !authorized(&live) || live["revision"].as_i64() != Some(occurrence.definition_revision)
            || live["enabled"] == false {
            return Ok(false);
        }
        let session_id = format!("auto_{}", occurrence.id);
        let started_ms = now_ms();
        let ws_root = if occurrence.definition.workspace_root.trim().is_empty() {
            String::new()
        } else {
            occurrence.definition.workspace_root.clone()
        };
        tx.upsert_session(&nola_types::Session {
            id: session_id.clone(),
            title: occurrence.definition.name.clone(),
            workspace_root: ws_root,
            model_connection: None,
            model_id: None,
            created_at_ms: started_ms,
            updated_at_ms: started_ms,
        })?;
        tx.set_kv(
            &format!("conv_meta:{session_id}"),
            &serde_json::json!({
                "origin": "automation",
                "automationId": occurrence.definition.id,
                "trigger": "scheduled",
            }),
        )?;
        let prompt = if live["format"] == "script" { &occurrence.definition.name } else { &occurrence.definition.prompt };
        tx.append_event(
            &session_id,
            "chat_user",
            serde_json::json!({"content": prompt, "attachments": []}),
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

fn automation_format_from_raw(raw_def: Option<&Value>) -> String {
    raw_def
        .and_then(|v| {
            ["format", "actionKind", "action_kind"]
                .iter()
                .find_map(|key| {
                    v.get(*key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
        })
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "agent".to_string())
}

fn is_llm_free_automation(store: &Store, automation_id: &str) -> bool {
    let raw_def = store
        .get_module_record::<Value>(KIND_AUTOMATION, automation_id)
        .ok()
        .flatten();
    matches!(
        automation_format_from_raw(raw_def.as_ref()).as_str(),
        "script" | "webhook"
    )
}

fn pending_occurrences(
    suite: &ModulesSuite,
    at: DateTime<Utc>,
    llm_available: bool,
) -> Result<Vec<ScheduledOccurrence>, nola_store::StoreError> {
    for rec in AutomationScheduler::find_due(suite, at) {
        if !llm_available && !is_llm_free_automation(&suite.store, &rec.id) {
            continue;
        }
        admit_occurrence(suite, &rec, at)?;
    }
    let mut queued = suite
        .store
        .list_module_records::<ScheduledOccurrence>(PENDING_OCCURRENCE)?;
    queued.retain(|occurrence| {
        occurrence.workspace == suite.workspace_root
            && (llm_available || is_llm_free_automation(&suite.store, &occurrence.definition.id))
    });
    queued.sort_by_key(|occurrence| occurrence.at);
    Ok(queued)
}

fn is_broad_system_root(path: &Path, user_home: Option<&Path>) -> bool {
    if path.parent().is_none() {
        return true;
    }
    if let Some(home) = user_home {
        if let (Ok(cp), Ok(ch)) = (std::fs::canonicalize(path), std::fs::canonicalize(home)) {
            if cp == ch {
                return true;
            }
        }
    }
    false
}

fn collect_runnable_occurrences(
    suite: &ModulesSuite,
    at: DateTime<Utc>,
    cancel: &AtomicBool,
    llm_available: bool,
) -> Result<(Vec<(ScheduledOccurrence, InFlightGuard)>, Vec<(String, Result<String, String>)>), nola_store::StoreError> {
    let due = pending_occurrences(suite, at, llm_available)?;
    let mut rejected = Vec::new();
    let mut runnable = Vec::new();
    let running_ids = in_flight_registry();
    for occurrence in due {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let rec = &occurrence.definition;
        let rec_ws = Path::new(&rec.workspace_root);
        let within_active = path_within_workspace(&suite.workspace_root, rec_ws);
        let authorized_external_ws = !within_active
            && rec_ws.is_absolute()
            && !is_broad_system_root(rec_ws, suite.user_home.as_deref())
            && std::fs::canonicalize(rec_ws).is_ok_and(|p| p.is_dir())
            && suite
                .store
                .get_module_record::<Value>(KIND_AUTOMATION, &rec.id)
                .ok()
                .flatten()
                .is_some_and(|raw| {
                    let stored_ws = raw
                        .get("workspaceRoot")
                        .or_else(|| raw.get("workspace_root"))
                        .or_else(|| raw.get("workspacePath"))
                        .or_else(|| raw.get("workspace_path"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    authorized(&raw)
                        && !stored_ws.is_empty()
                        && Path::new(stored_ws) == rec_ws
                        && raw
                            .get("authorizationFingerprint")
                            .and_then(Value::as_str)
                            .is_some_and(|fp| fp.trim().len() >= 16)
                });
        if !within_active && !authorized_external_ws {
            let err = format!(
                "automation workspace '{}' escapes active workspace root",
                rec.workspace_root
            );
            let _ = record_automation_run_stats(&suite.store, &rec.id, &rec.schedule, occurrence.at, false, Some(&err));
            let _ = suite.store.delete_module_record(PENDING_OCCURRENCE, &occurrence.id);
            rejected.push((rec.id.clone(), Err(err)));
            continue;
        }
        if let Some(guard) = try_acquire_in_flight(running_ids, in_flight_key(suite, &rec.id)) {
            runnable.push((occurrence, guard));
        }
    }
    Ok((runnable, rejected))
}

impl AutomationScheduler {
    pub fn find_due(suite: &ModulesSuite, at: DateTime<Utc>) -> Vec<AutomationRecord> {
        let now = at.timestamp_millis();
        suite
            .list_records::<Value>(KIND_AUTOMATION)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|raw| {
                if !authorized(&raw) {
                    return None;
                }
                let rec = parse_automation_value(&raw, &suite.workspace_root)?;
                if !rec.enabled {
                    return None;
                }
                let is_one_shot = raw.get("one_shot").and_then(Value::as_bool).unwrap_or(false)
                    || raw.get("oneShot").and_then(Value::as_bool).unwrap_or(false);
                if is_one_shot {
                    let target_ms = raw.get("run_at_ms").or_else(|| raw.get("runAtMs")).and_then(Value::as_i64)?;
                    return (rec.last_run_ms.is_none_or(|last| last < target_ms) && now >= target_ms).then_some(rec);
                }
                ScheduleZone::for_record(&raw).matches(&rec.schedule, at).then_some(rec)
            })
            .filter(|rec| {
                // Both the definition and persisted run stats guard against duplicate dispatch.
                let stats_last = suite.store
                    .get_module_record::<AutomationRunStats>(KIND_AUTOMATION_STATS, &rec.id)
                    .ok().flatten().and_then(|s| s.last_run_ms);
                rec.last_run_ms.max(stats_last)
                    .map(|last| last.div_euclid(60_000) < now.div_euclid(60_000))
                    .unwrap_or(true)
            })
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
        let (runnable, mut results) = match collect_runnable_occurrences(suite, at, &cancel, true) {
            Ok(pair) => pair,
            Err(e) => return vec![(String::new(), Err(e.to_string()))],
        };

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
                        if !matches!(start_occurrence(&suite.store, &occurrence), Ok(true)) {
                            return;
                        }
                        let rec = occurrence.definition;
                        let outcome = execute_automation_turn(
                            suite,
                            Some((&caller_c, &route_c)),
                            &policy_c,
                            &rec,
                            occurrence.definition_revision,
                            occurrence.at,
                            cancel_c,
                        );
                        parallel_results_ref
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((idx, rec.id, outcome));
                    });
                }
            });
            let mut completed = parallel_results.into_inner().unwrap_or_else(|e| e.into_inner());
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
        Self::spawn_due_with_optional_llm(suite, Some((caller, route)), policy, at, cancel)
    }

    /// Skip model discovery and HTTP client setup on idle desktop wakeups.
    pub fn has_scheduled_work(suite: &ModulesSuite, at: DateTime<Utc>) -> bool {
        !Self::find_due(suite, at).is_empty()
            || suite.store.list_module_records::<serde::de::IgnoredAny>(PENDING_OCCURRENCE)
                .map_or(true, |ids| !ids.is_empty())
    }

    pub fn spawn_due_with_optional_llm(
        suite: &Arc<ModulesSuite>,
        llm_route: Option<(Arc<dyn ModelCaller>, ModelRouteConfig)>,
        policy: EffectivePolicy,
        at: DateTime<Utc>,
        cancel: Arc<AtomicBool>,
    ) -> Vec<std::thread::JoinHandle<()>> {
        let Ok((runnable, _)) =
            collect_runnable_occurrences(suite, at, &cancel, llm_route.is_some())
        else {
            return Vec::new();
        };
        let mut handles = Vec::new();
        for (occurrence, guard) in runnable {
            let suite_c = Arc::clone(suite);
            let llm_route_c = llm_route
                .as_ref()
                .map(|(caller, route)| (Arc::clone(caller), route.clone()));
            let policy_c = policy.clone();
            let cancel_c = Arc::clone(&cancel);
            let name = format!("nola-automation-{}", occurrence.definition.id);
            if let Ok(handle) = std::thread::Builder::new().name(name).spawn(move || {
                let _in_flight = guard;
                if !matches!(start_occurrence(&suite_c.store, &occurrence), Ok(true)) {
                    return;
                }
                let llm_ref = llm_route_c.as_ref().map(|(c, r)| (c, r));
                let _ = execute_automation_turn(
                    &suite_c,
                    llm_ref,
                    &policy_c,
                    &occurrence.definition,
                    occurrence.definition_revision,
                    occurrence.at,
                    cancel_c,
                );
            }) {
                handles.push(handle);
            }
        }
        handles
    }
}

fn open_scheduler_vault(store: &Store) -> Option<Arc<Vault>> {
    let vault_path = store
        .get_kv("nola_vault_path")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("NOLA_VAULT_PATH")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
        })
        .or_else(|| {
            store
                .database_path()
                .ok()
                .flatten()
                .and_then(|p| p.parent().map(|d| d.join("vault.enc")))
        })?;
    Vault::open(vault_path).ok().map(Arc::new)
}

/// Display, approval and both execution paths must resolve the same script and directory.
pub fn automation_script(record: &Value) -> (String, String) {
    let args = crate::tool_helpers::Args(record);
    let embedded = args.str_any(&["userPrompt", "prompt"])
        .and_then(|text| serde_json::from_str::<Value>(text).ok()).unwrap_or_default();
    let script = args.str("script").or_else(|| embedded["script"].as_str()).unwrap_or_default();
    let cwd = args.str_any(&["cwd", "scriptCwd", "script_cwd"])
        .or_else(|| embedded["cwd"].as_str()).unwrap_or_default();
    (script.to_owned(), cwd.trim().to_owned())
}

pub fn execute_script(
    record: &Value, root: &Path, workspace: &Path, profile: nola_types::PermissionProfile,
    network: bool, cancel: Arc<AtomicBool>, timeout_secs: u64,
) -> Result<String, String> {
    if !authorized(record) || record["scriptApproved"] != true {
        return Err("script automation requires approval".into());
    }
    let (script, cwd) = automation_script(record);
    if script.trim().is_empty() { return Err("script automation has empty script body".into()); }
    let dir = workspace.join(cwd);
    if !path_within_workspace(root, &dir) || !dir.is_dir() {
        return Err("script automation requires an existing directory inside the workspace".into());
    }
    let mut ctx = ToolContext::new(&dir);
    ctx.permission_profile = profile;
    ctx.network_allowed = network;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.cancel = Some(cancel);
    let res = nola_tools::shell_pipeline::BashTool.execute(&ctx, serde_json::json!({
        "command": script, "timeout_secs": timeout_secs,
    }));
    let value = res.payload.to_model_value();
    let stdout = value["stdout"].as_str().unwrap_or_default();
    let stderr = value["stderr"].as_str().unwrap_or_default();
    let text = match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) if res.is_error => res.payload.to_model_string(),
        (_, true) => stdout.to_owned(),
        (true, false) => stderr.to_owned(),
        _ => format!("{stdout}\n[stderr]\n{stderr}"),
    };
    if res.is_error { Err(text) } else { Ok(text) }
}

pub fn deliver_webhook(url: &str, network: bool, payload: Value) -> Result<String, String> {
    use std::io::Read;
    if !network { return Err("network access disabled by policy".into()); }
    let (parsed, host, addrs) = nola_tools::web::resolve_and_validate_public_url(url.trim())?;
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs)
        .user_agent("Nola/2.0")
        .build().and_then(|client| client.post(parsed).json(&payload).send()).map_err(|e| e.to_string())?;
    let status = response.status();
    let mut buf = Vec::new();
    response.take(4096).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let preview: String = String::from_utf8_lossy(&buf).chars().take(1024).collect();
    let message = format!("HTTP {}: {}", status.as_u16(), preview);
    if status.is_success() { Ok(message) } else { Err(format!("webhook returned {message}")) }
}

fn execute_automation_turn(
    suite: &Arc<ModulesSuite>,
    llm_route: Option<(&Arc<dyn ModelCaller>, &ModelRouteConfig)>,
    policy: &EffectivePolicy,
    rec: &AutomationRecord,
    expected_revision: i64,
    at: DateTime<Utc>,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    let rec_ws = Path::new(&rec.workspace_root);
    let raw_def = suite
        .store
        .get_module_record::<Value>(KIND_AUTOMATION, &rec.id)
        .ok()
        .flatten();
    let live_revision = raw_def
        .as_ref()
        .and_then(|v| v.get("revision").and_then(Value::as_i64));
    let format = automation_format_from_raw(raw_def.as_ref());
    let active_caps = raw_def.as_ref().map(|def| {
        crate::automations_messaging::active_automation_approved_capabilities(&suite.store, &rec.id, def)
    }).unwrap_or_default();
    let mut effective_policy = policy.clone();
    let policy_apply_res =
        crate::tool_policy::apply_scheduled(&suite.store, &mut effective_policy, &active_caps);
    let shell_allowed = policy_apply_res.as_ref().copied().unwrap_or(false);
    let network_allowed = effective_policy.network_allowed;
    let occurrence_id = format!("{}:{}", rec.id, at.timestamp_millis().div_euclid(60_000));
    let approval_needed = Arc::new(AtomicBool::new(false));
    let mut terminal_ok_status = "answered";

    let outcome: Result<String, String> = if let Err(policy_err) = policy_apply_res {
        Err(format!("scheduled policy error: {policy_err}"))
    } else if live_revision != Some(expected_revision) {
        Err(format!(
            "stale occurrence aborted: automation '{}' revision changed after admission (expected {}, live {:?})",
            rec.id, expected_revision, live_revision
        ))
    } else if !raw_def.as_ref().is_some_and(authorized) {
        approval_needed.store(true, Ordering::Relaxed);
        Err("automation requires approval".into())
    } else if format == "script" {
        terminal_ok_status = "action_completed";
        if !shell_allowed {
            approval_needed.store(true, Ordering::Relaxed);
            Err("shell capability revoked or not authorized for this automation".into())
        } else {
            execute_script(raw_def.as_ref().unwrap(), rec_ws, rec_ws, effective_policy.profile,
                network_allowed, Arc::clone(&cancel), 120)
        }
    } else if format == "webhook" {
        terminal_ok_status = "action_completed";
        let url = raw_def.as_ref().and_then(|v| v["url"].as_str()).unwrap_or("");
        deliver_webhook(url, network_allowed, serde_json::json!({
            "automationId": rec.id, "name": rec.name, "prompt": rec.prompt,
            "scheduledAt": at.to_rfc3339(), "triggeredAt": Utc::now().to_rfc3339(),
        }))
    } else if let Some((caller, route)) = llm_route {
        let mut effective_prompt = rec.prompt.clone();
        let auto_session_id = format!("auto_{occurrence_id}");
        if format == "data_source" {
            let ds_id = raw_def
                .as_ref()
                .and_then(|v| v.get("url").and_then(Value::as_str))
                .map(str::trim)
                .unwrap_or("");
            if !ds_id.is_empty() {
                let ds_kind = suite
                    .store
                    .get_module_record::<Value>(crate::data_sources::KIND_DATA_SOURCE, ds_id)
                    .ok()
                    .flatten()
                    .and_then(|r| r["kind"].as_str().map(|s| s.to_ascii_lowercase()))
                    .unwrap_or_default();
                let is_remote_ds = matches!(ds_kind.as_str(), "http" | "rss" | "imap" | "url");
                if is_remote_ds && !network_allowed {
                    effective_prompt.push_str(&format!(
                        "\n\n[DataSource '{ds_id}' refresh skipped: network access is disabled for this automation.]"
                    ));
                } else {
                    let _ = crate::source_access::set_conversation_override(
                        &suite.store,
                        &auto_session_id,
                        ds_id,
                        &serde_json::json!("enabled"),
                    );
                    match crate::data_sources::index_data_source(&suite.store, ds_id) {
                        Ok(chunks) => {
                            effective_prompt.push_str(&format!(
                                "\n\n[DataSource '{ds_id}' refreshed: {chunks} chunk(s) indexed. Use document_search with source_id='{ds_id}' to inspect the latest content.]"
                            ));
                        }
                        Err(e) => {
                            effective_prompt.push_str(&format!(
                                "\n\n[DataSource '{ds_id}' refresh note: {e}]"
                            ));
                        }
                    }
                }
            }
        }
        let registry = suite.tool_registry();
        let engine = AgentEngine::new(suite.store.clone(), Arc::new(registry), Arc::clone(caller));
        let mut ctx = ToolContext::new(rec_ws);
        ctx.permission_profile = effective_policy.profile;
        ctx.network_allowed = network_allowed;
        ctx.sandbox_mode = SandboxMode::from_env();
        ctx.cancel = Some(Arc::clone(&cancel));

        let hooks = crate::local_models_plugins::load_configured_hooks(
            &suite.store,
            rec_ws,
            suite.user_home.as_deref(),
            effective_policy.workspace_trusted,
        );
        // A scheduled run has no person available to approve a pending action. Preserve
        // the model's explanation, but do not publish the run as a completed delivery.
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
                network_allowed,
            },
            policy: effective_policy,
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
        engine
            .run(&ctx, &effective_prompt, cfg, |_| {})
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
            })
    } else {
        Err("LLM route unavailable for scheduled agent automation".to_string())
    };

    let mut notify_channel_id: Option<String> = None;
    let mut finalized = false;
    suite.store.with_write_tx(|tx| {
        let Some(mut run) = tx.get_module_record::<Value>("automation_run", &occurrence_id)? else { return Ok(()); };
        if run["status"] != "running" { return Ok(()); }
        finalized = true;
        let finished = Utc::now();
        let finished_iso = finished.to_rfc3339();
        let (status, summary) = match &outcome {
            Ok(text) => (terminal_ok_status, text.as_str()),
            Err(reason) => ("failed", reason.as_str()),
        };
        run["status"] = Value::from(if outcome.is_ok() { "succeeded" } else { "failed" });
        run["finished_at_ms"] = Value::from(finished.timestamp_millis());
        run["updated_at_ms"] = run["finished_at_ms"].clone();
        tx.put_module_record("automation_run", &occurrence_id, &run)?;

        let mut definition = tx.get_module_record::<Value>(KIND_AUTOMATION, &rec.id)?;
        if let Some(def) = definition.as_mut() {
            let is_one_shot = def.get("one_shot").and_then(Value::as_bool).unwrap_or(false)
                || def.get("oneShot").and_then(Value::as_bool).unwrap_or(false);
            if is_one_shot && def.get("enabled").and_then(Value::as_bool) != Some(false) {
                def["enabled"] = Value::from(false);
                def["updated_at_ms"] = Value::from(finished.timestamp_millis());
                tx.put_module_record(KIND_AUTOMATION, &rec.id, def)?;
            }
        }
        let source = definition.as_ref();
        notify_channel_id = source
            .filter(|v| v["revision"].as_i64() == Some(expected_revision))
            .and_then(|v| {
                v.get("notifyChannelId")
                    .or_else(|| v.get("notify_channel_id"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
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
        save_automation_result(tx, &rec.id, &result, &rec.schedule, at, outcome.as_ref().err().map(String::as_str))
    }).map_err(|e| e.to_string())?;

    if finalized {
        if let Some(ch_id) = notify_channel_id {
            notify_result(suite, &ch_id, &rec.name, outcome.as_deref().unwrap_or_else(|e| e), outcome.is_err());
        }

        let mut notif_params = std::collections::BTreeMap::new();
        notif_params.insert("title".to_string(), rec.name.clone());
        notif_params.insert(
            "detail".to_string(),
            outcome
                .as_deref()
                .unwrap_or_else(|e| e.as_str())
                .chars()
                .take(240)
                .collect::<String>(),
        );
        let _ = crate::notifications::dispatch_notification(
            &suite.store,
            crate::notifications::NotificationCandidate {
                kind: if outcome.is_ok() {
                    crate::notifications::NotificationKind::AutomationCompleted
                } else {
                    crate::notifications::NotificationKind::AutomationFailed
                },
                dedupe_key: format!(
                    "automation:{}:{}:{}",
                    rec.id,
                    occurrence_id,
                    if outcome.is_ok() { "ok" } else { "err" }
                ),
                collapse_key: format!("automation:{}", rec.id),
                conversation_id: Some(format!("auto_{occurrence_id}")),
                run_id: Some(occurrence_id.clone()),
                params: notif_params,
                duration_secs: None,
                source_tag: None,
            },
            None,
        );
    }

    outcome
}

pub fn notify_result(suite: &ModulesSuite, channel_id: &str, name: &str, summary: &str, failed: bool) {
    if let Ok(Some(channel)) = suite.get_record::<MessagingChannel>(KIND_MESSAGING, channel_id) {
        let vault = open_scheduler_vault(&suite.store);
        let secret = resolve_channel_secret(&suite.store, vault.as_ref(), channel_id);
        let heading = if failed { "Nola Automation Failed" } else { "Nola Automation" };
        let msg = format!("[{heading}: {name}]\n{}", summary.chars().take(1500).collect::<String>());
        let _ = send_channel_message(&channel, &msg, None, secret.as_deref());
    }
}
