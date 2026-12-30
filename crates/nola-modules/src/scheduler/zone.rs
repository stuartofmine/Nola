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
        fn parse_utc_gmt_offset(raw: &str) -> Option<FixedOffset> {
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("utc")
                || trimmed.eq_ignore_ascii_case("gmt")
                || trimmed == "Z"
            {
                return FixedOffset::east_opt(0);
            }
            let rest = if trimmed.len() >= 3
                && (trimmed[..3].eq_ignore_ascii_case("utc") || trimmed[..3].eq_ignore_ascii_case("gmt"))
            {
                trimmed[3..].trim()
            } else {
                trimmed
            };
            if let Ok(parsed) = rest.parse::<FixedOffset>() {
                return Some(parsed);
            }
            let (sign, digits) = match rest.as_bytes().first().copied()? {
                b'+' => (1i32, &rest[1..]),
                b'-' => (-1i32, &rest[1..]),
                _ => return None,
            };
            let (hours, mins) = if let Some((h, m)) = digits.split_once(':') {
                (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?)
            } else if digits.len() == 4 {
                (digits[..2].parse::<i32>().ok()?, digits[2..].parse::<i32>().ok()?)
            } else {
                (digits.parse::<i32>().ok()?, 0)
            };
            if !(0..=23).contains(&hours) || !(0..=59).contains(&mins) {
                return None;
            }
            FixedOffset::east_opt(sign * (hours * 3600 + mins * 60))
        }

        let name = input["timezone"].as_str().unwrap_or_default().trim();
        if let Ok(tz) = name.parse() {
            return Self::Named(tz);
        }
        let offset = parse_utc_gmt_offset(name).or_else(|| {
            let secs = input["timezone_offset_secs"].as_i64()?;
            FixedOffset::east_opt(secs.try_into().ok()?)
        });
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
