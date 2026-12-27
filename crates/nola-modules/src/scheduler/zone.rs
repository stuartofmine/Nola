// SPDX-License-Identifier: AGPL-3.0-only
use chrono::{DateTime, Datelike, FixedOffset, Local, Months, TimeZone, Utc};
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum ScheduleZone {
    Named(chrono_tz::Tz),
    Fixed(FixedOffset),
    System,
}

impl ScheduleZone {
    pub(super) fn for_record(raw: &Value) -> Self {
        if raw["timezone"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            || super::should_use_local_timezone(raw)
        {
            Self::from_input(raw)
        } else {
            Self::Named(chrono_tz::UTC)
        }
    }

    pub(super) fn matches(self, cron: &str, at: DateTime<Utc>) -> bool {
        use super::cron_matches_tz;
        match self {
            Self::Named(tz) => cron_matches_tz(cron, at.with_timezone(&tz)),
            Self::Fixed(tz) => cron_matches_tz(cron, at.with_timezone(&tz)),
            Self::System => cron_matches_tz(cron, at.with_timezone(&Local)),
        }
    }

    pub fn from_input(input: &Value) -> Self {
        let name = input["timezone"].as_str().unwrap_or_default().trim();
        if let Ok(tz) = name.parse() {
            return Self::Named(tz);
        }
        let offset = if name.eq_ignore_ascii_case("utc")
            || name.eq_ignore_ascii_case("gmt")
            || name == "Z"
        {
            FixedOffset::east_opt(0)
        } else {
            name.trim_start_matches("GMT").parse().ok().or_else(|| {
                let secs = input["timezone_offset_secs"].as_i64()?;
                FixedOffset::east_opt(secs.try_into().ok()?)
            })
        };
        offset.map(Self::Fixed).unwrap_or(Self::System)
    }

    pub fn next(self, cron: &str, after: i64) -> Option<i64> {
        use super::next_scheduled_at_ms_tz as next;
        let utc = DateTime::from_timestamp_millis(after)?;
        match self {
            Self::Named(tz) => next(cron, utc.with_timezone(&tz)),
            Self::Fixed(tz) => next(cron, utc.with_timezone(&tz)),
            Self::System => next(cron, utc.with_timezone(&Local)),
        }
    }

    // Explicit monthly days clamp to month end. Cron day 31 instead skips shorter months.
    pub fn next_monthly(self, after: i64, day: u32, hour: u32, minute: u32) -> Option<i64> {
        fn next<T: TimeZone>(after: DateTime<T>, day: u32, hour: u32, minute: u32) -> Option<i64> {
            let mut first = after.date_naive().with_day(1)?;
            for _ in 0..3 {
                let following = first.checked_add_months(Months::new(1))?;
                let date = first.with_day(day).unwrap_or(following.pred_opt()?);
                let local = date.and_hms_opt(hour, minute, 0)?;
                if let Some(dt) = after
                    .timezone()
                    .from_local_datetime(&local)
                    .earliest()
                    .filter(|dt| dt > &after)
                {
                    return Some(dt.timestamp_millis());
                }
                first = following;
            }
            None
        }
        let utc = DateTime::<Utc>::from_timestamp_millis(after)?;
        match self {
            Self::Named(tz) => next(utc.with_timezone(&tz), day, hour, minute),
            Self::Fixed(tz) => next(utc.with_timezone(&tz), day, hour, minute),
            Self::System => next(utc.with_timezone(&Local), day, hour, minute),
        }
    }
}
