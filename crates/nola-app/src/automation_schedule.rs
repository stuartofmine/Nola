// SPDX-License-Identifier: AGPL-3.0-only
use crate::json_args::JsonValueExt;
use nola_modules::scheduler::ScheduleZone;
use serde_json::{json, Value};
use std::path::Path;

/// Core-owned Automation recurrence & due-occurrence planner backed by
/// `nola_modules::scheduler` so iOS `BGTaskScheduler`, Android `WorkManager`,
/// and macOS `NSBackgroundActivityScheduler` share identical cron semantics.
///
/// Supports either:
/// - Single schedule: `{"schedule": "0 9 * * 1-5", "now_ms": ..., "count": 5, "timezone_offset_secs": 28800}`
///   (or `{"frequency": "weekdays", "time": "09:00", "weekday": 1}`)
/// - Batch evaluation: `{"automations": [...], "now_ms": ..., "timezone_offset_secs": ...}`
pub fn automation_plan_json(req: &Value) -> Value {
    let now_ms = req.i64_any(&["now_ms"]).unwrap_or_else(nola_types::now_ms);
    let zone = ScheduleZone::from_input(req);
    let count = req.u64_any(&["count"]).unwrap_or(1).clamp(1, 20) as usize;

    if let Some(arr) = req.arr_any(&["automations"]) {
        let mut items = Vec::with_capacity(arr.len());
        let mut due_ids = Vec::new();
        let mut earliest_next_ms: Option<i64> = None;

        for raw in arr {
            let Some(rec) = nola_modules::scheduler::parse_automation_value(raw, Path::new("."))
            else {
                continue;
            };
            let is_one_shot = raw.bool_any(&["one_shot", "oneShot"]).unwrap_or(false);
            let (upcoming, next_ms, is_due, valid) = if is_one_shot {
                let target_ms = raw.i64_any(&["run_at_ms", "runAtMs"]);
                let next_ms = if rec.enabled {
                    target_ms.filter(|&t| t > now_ms)
                } else {
                    None
                };
                let upcoming: Vec<i64> = next_ms.into_iter().collect();
                let is_due = rec.enabled
                    && target_ms.is_some_and(|t| {
                        rec.last_run_ms.is_none_or(|last| last < t) && now_ms >= t
                    });
                (upcoming, next_ms, is_due, target_ms.is_some())
            } else {
                let rec_zone = if raw.str_non_empty(&["timezone"]).is_some()
                    || raw.i64_any(&["timezone_offset_secs"]).is_some()
                {
                    ScheduleZone::from_input(raw)
                } else {
                    zone
                };
                let upcoming = compute_upcoming_runs(&rec.schedule, now_ms, rec_zone, count);
                let next_ms = upcoming.first().copied();
                let is_due = if rec.enabled {
                    is_automation_due(&rec.schedule, rec.last_run_ms, now_ms, rec_zone)
                } else {
                    false
                };
                (upcoming, next_ms, is_due, next_ms.is_some())
            };
            if is_due {
                due_ids.push(rec.id.clone());
            }
            if rec.enabled {
                if let Some(n) = next_ms {
                    earliest_next_ms = Some(match earliest_next_ms {
                        Some(cur) => cur.min(n),
                        None => n,
                    });
                }
            }
            items.push(json!({
                "id": rec.id,
                "name": rec.name,
                "enabled": rec.enabled,
                "one_shot": is_one_shot,
                "run_at_ms": raw.i64_any(&["run_at_ms", "runAtMs"]),
                "schedule": rec.schedule,
                "valid": valid,
                "is_due": is_due,
                "next_run_ms": next_ms,
                "upcoming_runs_ms": upcoming,
            }));
        }

        return json!({
            "ok": true,
            "now_ms": now_ms,
            "due_ids": due_ids,
            "earliest_next_run_ms": earliest_next_ms,
            "items": items,
        });
    }

    let is_one_shot = req.bool_any(&["one_shot", "oneShot"]).unwrap_or(false)
        || req.i64_any(&["run_at_ms", "runAtMs"]).is_some();
    if is_one_shot {
        let target_ms = req.i64_any(&["run_at_ms", "runAtMs"]);
        let enabled = req.bool_any(&["enabled"]).unwrap_or(true);
        let last_run_ms = req.i64_any(&["last_run_ms", "lastRunMs"]);
        let next_ms = if enabled {
            target_ms.filter(|&t| t > now_ms)
        } else {
            None
        };
        let upcoming: Vec<i64> = next_ms.into_iter().collect();
        let is_due = enabled
            && target_ms.is_some_and(|t| last_run_ms.is_none_or(|last| last < t) && now_ms >= t);
        let cron = req.str_non_empty(&["schedule", "cron"]).unwrap_or("");
        return json!({
            "ok": target_ms.is_some(),
            "one_shot": true,
            "run_at_ms": target_ms,
            "schedule": cron,
            "valid": target_ms.is_some(),
            "now_ms": now_ms,
            "is_due": is_due,
            "next_run_ms": next_ms,
            "upcoming_runs_ms": upcoming,
        });
    }

    let cron = if let Some(explicit) = req.str_non_empty(&["schedule", "cron"]) {
        explicit.to_string()
    } else {
        let freq = req.str_or(&["frequency"], "daily");
        nola_modules::scheduler::derive_cron_from_frequency(
            freq,
            req.str_any(&["time"]),
            req.get("weekday"),
        )
    };

    let last_run_ms = req.i64_any(&["last_run_ms", "lastRunMs"]);
    let upcoming = compute_upcoming_runs(&cron, now_ms, zone, count);
    let next_ms = upcoming.first().copied();
    let is_due = is_automation_due(&cron, last_run_ms, now_ms, zone);

    json!({
        "ok": next_ms.is_some(),
        "schedule": cron,
        "valid": next_ms.is_some(),
        "now_ms": now_ms,
        "is_due": is_due,
        "next_run_ms": next_ms,
        "upcoming_runs_ms": upcoming,
    })
}

fn compute_upcoming_runs(
    cron_expr: &str,
    after_ms: i64,
    zone: ScheduleZone,
    count: usize,
) -> Vec<i64> {
    let mut out = Vec::with_capacity(count);
    let mut cursor_ms = after_ms;
    for _ in 0..count {
        let next = zone.next(cron_expr, cursor_ms);
        let Some(ts) = next else { break };
        out.push(ts);
        cursor_ms = ts;
    }
    out
}

fn is_automation_due(cron: &str, last: Option<i64>, now: i64, zone: ScheduleZone) -> bool {
    let start = now.saturating_sub(now.rem_euclid(60_000));
    if last.is_some_and(|ts| ts >= start) {
        return false;
    }
    zone.next(cron, last.unwrap_or_else(|| start.saturating_sub(1)))
        .is_some_and(|ts| ts <= now)
}
