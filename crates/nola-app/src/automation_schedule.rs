// SPDX-License-Identifier: AGPL-3.0-only
use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;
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
///
/// With a `locale` the plan of a single schedule also says in words when it runs, see [`schedule_text`].
pub fn automation_plan_json(req: &Value) -> Value {
    let mut plan = plan(req);
    if let Some(locale) = req.str_non_empty(&["locale"]) { plan["schedule_text"] = json!(schedule_text(req, TuiLocale::from_lang_str(locale), None)); }
    plan
}

fn plan(req: &Value) -> Value {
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

/// When a task runs, as every client shows it: "每周日 09:00", "Every day at 09:00 · UTC".
/// The date of a task that runs once is left to the client, which knows the time zone of the reader.
/// The zone is named when it is not the one that the reader is in.
pub(crate) fn schedule_text(task: &Value, locale: TuiLocale, here: Option<&str>) -> String {
    let frequency = task.str_or(&["frequency"], "").trim().to_ascii_lowercase();
    if task.bool_any(&["one_shot", "oneShot"]).unwrap_or(false) || matches!(frequency.as_str(), "once" | "one_shot") {
        return locale.pick(["One-time", "一次性", "一次性", "1 回のみ", "한 번만", "Einmalig", "Una sola vez", "Une seule fois", "Однократно", "Única vez", "لمرة واحدة", "Una tantum", "एक बार", "Sekali"]).into();
    }
    let own = matches!(frequency.as_str(), "" | "custom_cron" | "cron").then(|| task.str_non_empty(&["cron", "schedule"])).flatten();
    let cron = own.map_or_else(|| nola_modules::scheduler::derive_cron_from_frequency(&frequency, task.str_any(&["time"]), task.get("weekday")), str::to_owned);
    if cron.trim().is_empty() {
        return locale.pick(["Only when started by hand", "仅手动运行", "僅手動執行", "手動でのみ実行", "직접 실행할 때만", "Nur bei manuellem Start", "Solo al iniciarla a mano",
            "Seulement au lancement manuel", "Только при запуске вручную", "Somente quando iniciado manualmente", "فقط عند التشغيل يدويًا", "Solo quando avviato manualmente", "केवल मैन्युअल रूप से शुरू करने पर", "Hanya saat dijalankan secara manual"]).into();
    }
    let text = cron_text(&cron, locale).unwrap_or_else(|| format!("Cron {}", cron.trim()));
    match task.str_non_empty(&["timezone"]).filter(|zone| !zone.eq_ignore_ascii_case("local") && Some(*zone) != here) {
        Some(zone) => format!("{text} · {zone}"),
        None => text,
    }
}

/// The usual rhythms in words. The others stay as they were written.
fn cron_text(cron: &str, locale: TuiLocale) -> Option<String> {
    let [minute, hour, day, "*", weekday] = cron.split_whitespace().collect::<Vec<_>>()[..] else { return None };
    let number = |field: &str| field.parse::<u32>().ok();
    let every = |field: &str| field.strip_prefix("*/").and_then(number);
    if (day, weekday) == ("*", "*") {
        if hour == "*" {
            if let Some(gap) = every(minute).or((minute == "*").then_some(1)) {
                if gap == 1 { return Some(locale.pick(["Every minute", "每分钟", "每分鐘", "毎分", "매분", "Jede Minute", "Cada minuto", "Chaque minute", "Каждую минуту", "A cada minuto", "كل دقيقة", "Ogni minuto", "हर मिनट", "Setiap menit"]).into()); }
                return Some(locale.fmt(["Every {0} minutes", "每 {0} 分钟", "每 {0} 分鐘", "{0} 分ごと", "{0}분마다", "Alle {0} Minuten", "Cada {0} minutos", "Toutes les {0} minutes", "Каждые {0} мин.", "A cada {0} minutos", "كل {0} دقائق", "Ogni {0} minuti", "हर {0} मिनट में", "Setiap {0} menit"], &[("{0}", &gap.to_string())]));
            }
            let minute = number(minute)?;
            if minute == 0 { return Some(locale.pick(["Every hour", "每小时", "每小時", "毎時", "매시간", "Stündlich", "Cada hora", "Toutes les heures", "Каждый час", "A cada hora", "كل ساعة", "Ogni ora", "हर घंटे", "Setiap jam"]).into()); }
            return Some(locale.fmt(["Every hour at :{0}", "每小时的第 {1} 分", "每小時的第 {1} 分", "毎時 {1} 分", "매시간 {1}분", "Stündlich um :{0}", "Cada hora a los {1} min", "Toutes les heures à :{0}", "Каждый час в :{0}", "A cada hora aos :{0}", "كل ساعة عند الدقيقة :{0}", "Ogni ora al minuto :{0}", "हर घंटे :{0} पर", "Setiap jam pada :{0}"],
                &[("{0}", &format!("{minute:02}")), ("{1}", &minute.to_string())]));
        }
        if let (Some(gap), Some(0)) = (every(hour), number(minute)) {
            return Some(locale.fmt(["Every {0} hours", "每 {0} 小时", "每 {0} 小時", "{0} 時間ごと", "{0}시간마다", "Alle {0} Stunden", "Cada {0} horas", "Toutes les {0} heures", "Каждые {0} ч.", "A cada {0} horas", "كل {0} ساعات", "Ogni {0} ore", "हर {0} घंटे में", "Setiap {0} jam"], &[("{0}", &gap.to_string())]));
        }
    }
    let time = format!("{:02}:{:02}", number(hour)?, number(minute)?);
    let at = |rows: [&str; 14], what: &str| locale.fmt(rows, &[("{0}", what), ("{1}", &time)]);
    match (day, weekday) {
        ("*", "*") => Some(at(["Every day at {1}", "每天 {1}", "每天 {1}", "毎日 {1}", "매일 {1}", "Täglich um {1}", "Cada día, {1}", "Tous les jours à {1}", "Ежедневно в {1}", "Todos os dias às {1}", "كل يوم الساعة {1}", "Ogni giorno alle {1}", "हर दिन {1} बजे", "Setiap hari pukul {1}"], "")),
        ("*", "1-5") => Some(at(["Weekdays at {1}", "工作日 {1}", "平日 {1}", "平日 {1}", "평일 {1}", "Werktags um {1}", "Días laborables, {1}", "Jours ouvrés à {1}", "По будням в {1}", "Dias úteis às {1}", "أيام الأسبوع الساعة {1}", "Giorni feriali alle {1}", "कार्यदिवसों में {1} बजे", "Hari kerja pukul {1}"], "")),
        ("*", weekday) => {
            let names = locale.pick(["Sunday Monday Tuesday Wednesday Thursday Friday Saturday", "日 一 二 三 四 五 六", "日 一 二 三 四 五 六", "日 月 火 水 木 金 土", "일 월 화 수 목 금 토",
                "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag", "domingo lunes martes miércoles jueves viernes sábado", "dimanche lundi mardi mercredi jeudi vendredi samedi",
                "воскресеньям понедельникам вторникам средам четвергам пятницам субботам", "Domingo Segunda-feira Terça-feira Quarta-feira Quinta-feira Sexta-feira Sábado", "الأحد الإثنين الثلاثاء الأربعاء الخميس الجمعة السبت", "Domenica Lunedì Martedì Mercoledì Giovedì Venerdì Sabato", "रविवार सोमवार मंगलवार बुधवार गुरुवार शुक्रवार शनिवार", "Minggu Senin Selasa Rabu Kamis Jumat Sabtu"]);
            let name = names.split(' ').nth(number(weekday)? as usize % 7)?;
            Some(at(["Every {0} at {1}", "每周{0} {1}", "每週{0} {1}", "毎週{0}曜日 {1}", "매주 {0}요일 {1}", "Jeden {0} um {1}", "Cada {0}, {1}", "Chaque {0} à {1}", "По {0} в {1}", "Todo(a) {0} às {1}", "كل {0} الساعة {1}", "Ogni {0} alle {1}", "हर {0} को {1} बजे", "Setiap {0} pukul {1}"], name))
        }
        (day, "*") => Some(at(["Day {0} of every month at {1}", "每月 {0} 日 {1}", "每月 {0} 日 {1}", "毎月 {0} 日 {1}", "매월 {0}일 {1}", "Am {0}. jedes Monats um {1}", "El día {0} de cada mes, {1}", "Le {0} de chaque mois à {1}", "{0}-го числа каждого месяца в {1}", "Dia {0} de cada mês às {1}", "اليوم {0} من كل شهر الساعة {1}", "Il giorno {0} di ogni mese alle {1}", "हर महीने के दिन {0} को {1} बजे", "Tanggal {0} setiap bulan pukul {1}"], &number(day)?.to_string())),
        _ => None,
    }
}

/// Adds to each task of an answer what a card says about it.
pub(crate) fn describe(store: &nola_store::Store, answer: &mut Value, locale: TuiLocale) {
    for key in ["actions", "automations", "action", "automation"] {
        let tasks: Vec<&mut Value> = match answer.get_mut(key) {
            Some(Value::Array(tasks)) => tasks.iter_mut().collect(),
            Some(task) if task.is_object() => vec![task],
            _ => continue,
        };
        crate::automation_results::describe_tasks(store, tasks, locale, None);
    }
}
