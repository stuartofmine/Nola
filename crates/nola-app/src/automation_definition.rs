// SPDX-License-Identifier: AGPL-3.0-only
//! Definition mutations shared by the Host, daemon and native command bridge.
use crate::json_args::{pick_val, JsonValueExt, StorageErrExt};
use nola_modules::automations_messaging::write_automation_grants;
use crate::web_api::{
    canonical_automation_format, compute_automation_authorization_fingerprint as fingerprint,
    normalize_automation_record as project,
};
use chrono::Utc;
use nola_modules::scheduler::valid_cron_expression;
use nola_store::{Store, StoreError, StoreTx};
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};
use std::collections::HashSet;

type Result<T> = std::result::Result<T, (&'static str, String)>;
const KIND: &str = "automation";
const APPROVAL: &[&str] = &[
    "authorizationApproved", "authorization_approved", "authorizationFingerprint",
    "authorization_fingerprint", "authorizedAtMs", "authorized_at_ms", "scriptApproved", "script_approved",
];

pub(crate) enum Change<'a> {
    Create(&'a Value),
    Replace(&'a Value),
    Patch(&'a Value),
    Enable(bool),
    Approve { script: bool, enable: bool, confirmed: bool, capabilities: Option<&'a Value> },
    Delete,
}

fn invalid(message: &str) -> (&'static str, String) {
    ("invalid_argument", message.into())
}

fn definition(record: &Value) -> Result<()> {
    if !record.is_object() {
        return Err(invalid("expected an automation definition"));
    }
    Ok(())
}

fn revision(record: &Value) -> u64 {
    record["revision"].as_u64().unwrap_or(1)
}

fn remove(tx: &StoreTx<'_>, id: &str) -> std::result::Result<(), StoreError> {
    tx.delete_module_record(KIND, id)?;
    write_automation_grants(tx, id, None)
}

// Preserve individually revoked grants on harmless edits. Only an explicit approval
// may issue them again. Native execution specs can hold a prompt outside userPrompt.
fn finish(mut next: Value, old: Option<&Value>, id: &str, ts: i64, approve: bool, revoke: bool) -> Value {
    let old_run_at = old.and_then(|v| v.i64_any(&["run_at_ms", "runAtMs"]));
    let new_run_at = next.i64_any(&["run_at_ms", "runAtMs"]);
    let rescheduled_newer = match (old_run_at, new_run_at) {
        (Some(prev_ms), Some(next_ms)) => next_ms > prev_ms,
        (None, Some(_)) => true,
        _ => false,
    };
    let fields = next.as_object_mut().expect("validated definition");
    for key in APPROVAL { fields.remove(*key); }
    for key in ["nextScheduledAt", "next_scheduled_at_ms"] { fields.remove(key); }
    // Execution history belongs to the scheduler, not the editor or import payload.
    // Clear last_run_ms when a one-shot automation is rescheduled to a newer target timestamp.
    for key in ["last_run_ms", "lastRunMs", "latestResult"] {
        fields.remove(key);
        if rescheduled_newer && matches!(key, "last_run_ms" | "lastRunMs") {
            continue;
        }
        if let Some(value) = old.and_then(|v| v.get(key)) { fields.insert(key.into(), value.clone()); }
    }
    let rev = old.map_or(1, |v| revision(v) + 1);
    next["id"] = json!(id);
    next["revision"] = json!(rev);
    next["created_at_ms"] = json!(old.and_then(|v| v["created_at_ms"].as_i64()).unwrap_or(ts));
    next["updated_at_ms"] = json!(ts);
    next["updatedAt"] = json!(Utc::now().to_rfc3339());
    let fp = fingerprint(&next);
    if !approve && !revoke {
        if let Some(prev) = old.filter(|v| fingerprint(v) == fp &&
            ["executionSpec", "execution_spec", "notifyChannelId", "notify_channel_id"]
                .iter().all(|key| v.get(*key) == next.get(*key))) {
            for key in APPROVAL {
                if let Some(value) = prev.get(*key) { next[*key] = value.clone(); }
            }
            return next;
        }
    }
    next["authorizationApproved"] = json!(approve);
    if canonical_automation_format(next["format"].as_str()) == "script" {
        next["scriptApproved"] = json!(approve);
    }
    next["authorizationFingerprint"] = json!(approve.then_some(fp));
    next["authorizedAtMs"] = json!(approve.then_some(ts));
    next
}

fn merge(old: &Value, patch: &Value) -> Result<Value> {
    definition(patch)?;
    let mut next = old.clone();
    let prev = canonical_automation_format(old["format"].as_str());
    let format = canonical_automation_format(patch["format"].as_str().or(Some(&prev)));
    let fields = next.as_object_mut().ok_or_else(|| invalid("invalid stored automation"))?;
    if format != prev {
        for k in ["url","path","query","sourceId","script","cwd","scriptCwd","userPrompt","prompt"] {
            fields.remove(k);
        }
    }
    for (k, v) in patch.as_object().unwrap() {
        if !matches!(k.as_str(), "type" | "expectedRevision" | "expected_revision" | "id" | "revision") {
            fields.insert(k.clone(), v.clone());
        }
    }
    for (key, aliases) in [
        ("userPrompt", &["prompt"][..]),
        ("approvedCapabilities", &["approved_capabilities"]),
        ("url", &["sourceId","path","query"]),
        ("cron", &["schedule"]),
        ("scriptCwd", &["cwd","script_cwd"]),
    ] {
        if patch.get(key).is_none() {
            if let Some(value) = patch.val_any(aliases) { fields.insert(key.into(), value.clone()); }
        }
    }
    if patch.get("format").is_some() { fields.insert("format".into(), json!(format)); }
    if patch.get("schedule").is_none() && old.get("schedule").is_some() {
        if let Some(cron) = patch.get("cron") { fields.insert("schedule".into(), cron.clone()); }
    }
    if let Some(freq) = patch["frequency"].as_str() {
        if freq != "weekly" { fields.remove("weekday"); }
        if !freq.eq_ignore_ascii_case("custom_cron") {
            fields.remove("cron");
            fields.remove("schedule");
        }
    }
    if format == "script" {
        // Store only the script envelope consumed by both manual and scheduled runs.
        if patch.get("userPrompt").is_some() && patch.get("script").is_none() {
            fields.remove("script");
            if patch.get("scriptCwd").is_none() && patch.get("cwd").is_none() { fields.remove("scriptCwd"); }
        }
        if patch.get("scriptCwd").is_some() && patch.get("cwd").is_none() { fields.remove("cwd"); }
        let normalized = project(&next);
        let obj = next.as_object_mut().unwrap();
        for key in ["script", "cwd", "script_cwd", "prompt"] { obj.remove(key); }
        for key in ["userPrompt", "scriptCwd"] { obj.insert(key.into(), normalized[key].clone()); }
    } else if let Some(prompt) = patch.val_any(&["userPrompt", "prompt"]) {
        if next.get("prompt").is_some() { next["prompt"] = prompt.clone(); }
        if let Some(spec_prompt) = next.pointer_mut("/executionSpec/spec/prompt") { *spec_prompt = prompt.clone(); }
    }
    Ok(next)
}

fn validate_schedule(next: &Value) -> Result<()> {
    let cron = next.str_or(&["cron", "schedule"], "").trim();
    if (!cron.is_empty() || next.str_or(&["frequency"], "").eq_ignore_ascii_case("custom_cron"))
        && !valid_cron_expression(cron) {
        return Err(("invalid_cron", "expected a valid 5-field cron expression".into()));
    }
    Ok(())
}

fn clear_sessions(store: &Store, ids: Vec<String>) {
    if !ids.is_empty() { crate::security_policy::clear_hub_session_grants(store, &ids, false); }
}

pub(crate) fn apply(store: &Store, id: Option<&str>, expected: Option<&Value>, change: Change<'_>) -> Result<Value> {
    let id = match id {
        Some(id) if !id.trim().is_empty() => id.to_owned(),
        None if matches!(change, Change::Create(_) | Change::Replace(_)) => new_id(),
        _ => return Err(invalid("missing automation id")),
    };
    let expected = expected.map(|v| v.as_u64().ok_or_else(|| invalid("invalid expected revision"))).transpose()?;
    let mut refresh = false;
    let result = store.with_write_tx(|tx| {
        let stored = tx.get_module_record::<Value>(KIND, &id)?;
        let old = stored.as_ref();
        let actual = old.map_or(0, revision);
        if old.is_some_and(|v| !v.is_object()) || actual >= i64::MAX as u64 {
            return Ok(Err(invalid("invalid stored automation")));
        }
        if expected.is_some_and(|rev| rev != actual) || (old.is_some() && matches!(change, Change::Create(_))) {
            let detail = json!({"error":"revision_conflict", "code":"automation_revision_conflict",
                "expectedRevision":expected.unwrap_or(0), "actualRevision":actual});
            return Ok(Err(("revision_conflict",detail.to_string())));
        }
        if matches!(change, Change::Delete) {
            if old.is_some() { remove(tx, &id)?; }
            return Ok(Ok(json!(old.is_some())));
        }
        let prepare = || -> Result<Value> {
            let existing = || old.ok_or_else(|| ("not_found",format!("automation '{id}' not found")));
            let mut approve = false;
            let mut revoke = false;
            let next = match change {
                Change::Create(v) | Change::Replace(v) => {
                    definition(v)?;
                    if matches!(change, Change::Replace(_)) && old.is_some_and(|r| equivalent(r, v)) {
                        return Ok(existing()?.clone());
                    }
                    v.clone()
                }
                Change::Patch(v) => {
                    revoke = v.bool_any(&["authorizationApproved","authorization_approved"]) == Some(false);
                    merge(existing()?, v)?
                }
                Change::Enable(enabled) => {
                    let mut v = existing()?.clone();
                    v["enabled"] = json!(enabled);
                    v
                }
                Change::Approve { script, enable, confirmed, capabilities } => {
                    let mut v = existing()?.clone();
                    let format = canonical_automation_format(v["format"].as_str());
                    if format == "script" && (!script || !confirmed) {
                        return Err(("confirm_safety_required","explicit script approval required".into()));
                    }
                    if script && format != "script" { return Err(invalid("expected a script automation")); }
                    if let Some(caps) = capabilities {
                        if !caps.is_array() { return Err(invalid("expected capabilities array")); }
                        v["approvedCapabilities"] = caps.clone();
                    }
                    if script && (nola_modules::scheduler::automation_script(&v).0.trim().is_empty()
                        || !nola_modules::automations_messaging::automation_capabilities(&v, &format).contains(&"shell")) {
                        return Err(invalid("script and shell capability required"));
                    }
                    if enable { v["enabled"] = json!(true); }
                    approve = true;
                    v
                }
                Change::Delete => unreachable!(),
            };
            if !matches!(change, Change::Enable(_) | Change::Approve { .. }) { validate_schedule(&next)?; }
            // It would run at once, at a time that nobody asked for.
            let once = |task: &Value| task.bool_any(&["one_shot", "oneShot"]) == Some(true) && task.i64_any(&["run_at_ms", "runAtMs"]).is_some_and(|at| at <= now_ms());
            if next["enabled"] == true && once(&next) && old.is_some_and(|task| task["enabled"] == false && once(task)) {
                return Err(("schedule_in_past", "the time of this task is over".into()));
            }
            Ok(finish(next, old, &id, now_ms(), approve, revoke))
        };
        let next = match prepare() { Ok(v) => v, Err(e) => return Ok(Err(e)) };
        if old != Some(&next) {
            refresh = matches!(change, Change::Approve { .. }) || next["authorizationApproved"] == false;
            tx.put_module_record(KIND, &id, &next)?;
            if refresh { write_automation_grants(tx, &id, Some(&next))?; }
        }
        Ok(Ok(next))
    }).storage_err()??;
    if refresh || result == true { clear_sessions(store, vec![format!("automation:{id}")]); }
    Ok(result)
}

// Transport timestamps and approvals are not part of an imported definition.
fn equivalent(a: &Value, b: &Value) -> bool {
    let content = |v: &Value| {
        let mut copy = v.clone();
        if let Some(fields) = copy.as_object_mut() {
            fields.retain(|k,_| !APPROVAL.contains(&k.as_str()) && !matches!(k.as_str(),
                "id" | "revision" | "created_at_ms" | "updated_at_ms" | "updatedAt"));
        }
        copy
    };
    content(a) == content(b)
}

pub(crate) fn reconcile(store: &Store, layers: &[&Value]) -> Result<Value> {
    let rows = pick_val(layers, &["inputs"]).and_then(Value::as_array).ok_or_else(|| invalid("missing inputs"))?;
    let formats = pick_val(layers, &["schedule_formats"]).and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.iter().all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())))
        .ok_or_else(|| invalid("missing schedule formats"))?;
    let ts = now_ms();
    let mut ids = HashSet::new();
    for row in rows {
        let id = row.str_non_empty(&["id"]).ok_or_else(|| invalid("missing automation id"))?;
        if row["id"] != id || !ids.insert(id) || !formats.contains(&row["schedule_format"]) {
            return Err(invalid("duplicate id or unexpected schedule format"));
        }
        validate_schedule(row)?;
    }
    let mut clear = Vec::new();
    let result = store.with_write_tx(|tx| {
        let mut result = Vec::with_capacity(rows.len());
        let mut changed = Vec::new();
        for item in rows {
            let id = item["id"].as_str().unwrap();
            let prev = tx.get_module_record::<Value>(KIND, id)?;
            if let Some(old) = prev.as_ref() {
                if old["schedule_format"] != item["schedule_format"] {
                    return Ok(Err(invalid("automation belongs to another schedule format")));
                }
                if revision(old) >= i64::MAX as u64 {
                    return Ok(Err(invalid("automation revision exhausted")));
                }
                if equivalent(old, item) {
                    result.push(prev.unwrap());
                    continue;
                }
            }
            changed.push((id, result.len()));
            result.push(finish(item.clone(), prev.as_ref(), id, ts, false, false));
        }
        // Validate every scope before the first write, in the same transaction.
        for (id, index) in changed {
            let next = &result[index];
            tx.put_module_record(KIND, id, next)?;
            if next["authorizationApproved"] == false {
                write_automation_grants(tx, id, Some(next))?;
                clear.push(format!("automation:{id}"));
            }
        }
        for id in tx.list_module_record_ids(KIND)? {
            if !ids.contains(id.as_str()) && tx.get_module_record::<Value>(KIND,&id)?
                .is_some_and(|v| formats.contains(&v["schedule_format"])) {
                remove(tx, &id)?;
                clear.push(format!("automation:{id}"));
            }
        }
        Ok(Ok(result))
    }).storage_err()??;
    clear_sessions(store, clear);
    Ok(Value::Array(result))
}

/// Earlier versions of the phone apps kept when a task runs where Core did not look: the iPhone inside the data source,
/// Android in a text of its own. Each becomes a task that Core can read. It keeps the id, so its history stays with it.
pub(crate) fn adopt_phone_schedules(store: &Store) -> std::result::Result<(), StoreError> {
    const ADOPTED: &str = "phone_schedules_adopted";
    if store.get_kv(ADOPTED)?.is_some() { return Ok(()); }
    store.with_write_tx(|tx| {
        let now = now_ms();
        let left: Vec<Value> = tx.list_module_records::<Value>(KIND)?.into_iter()
            .filter(|task| task["schedule_format"] == "ios.scheduled_url_report" && task.str_non_empty(&["frequency"]).is_none()).collect();
        let mut kept = HashSet::new();
        for mut record in tx.list_module_records::<Value>("data_source")? {
            let Some(id) = record["id"].as_str().filter(|_| record["deleted_at_ms"].is_null()).map(str::to_owned) else { continue };
            let id = id.as_str();
            let Some(source) = record.pointer("/configuration/parameters/metadataJSON").and_then(Value::as_str)
                .and_then(|text| serde_json::from_str::<Value>(text).ok()).filter(|meta| meta["owner"] == "ios.url_fetcher")
                .map(|mut meta| meta["source"].take()) else { continue };
            let frequency = source.str_or(&["scheduleFrequency"], "");
            let time = source.str_non_empty(&["scheduledTimeISO"]);
            let cron = source.str_or(&["scheduleCron", "cron"], "").trim();
            let run_at = source["scheduledDate"].as_str().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).map(|at| at.timestamp_millis());
            let complete = match frequency {
                "daily" | "weekdays" | "weekly" | "monthly" | "hourly" => time.is_some(),
                "once" => run_at.is_some(),
                "custom_cron" => valid_cron_expression(cron),
                "every_5m" | "every_15m" | "every_30m" | "manual" => true,
                _ => false,
            };
            if !complete { continue; }
            let prompt = source.str_or(&["userPrompt"], "").trim();
            // Its time has passed while the old version still had to run it, or it has run.
            let over = frequency == "once" && run_at.is_some_and(|at| at <= now);
            let mut task = json!({
                "id": id, "name": record["name"], "format": "agent", "userPrompt": prompt, "frequency": frequency, "timezone": "local",
                "enabled": record.bool_any(&["default_enabled", "enabled"]).unwrap_or(true) && !over,
                "schedule_format": "ios.scheduled_url_report",
                "execution_spec": {"kind": "agent", "spec": {
                    "prompt": prompt, "execution_scope": {"kind": "device_local", "host_id": "ios-local"}, "permission_profile": "cautious",
                    "model_selection": source.str_non_empty(&["preferredModel"]).unwrap_or("use_current_default_at_admission"),
                    "context_refs": [{"kind": "web_source", "id": id}], "skill_refs": [],
                }},
            });
            if let Some(time) = time { task["time"] = json!(time); }
            if frequency == "weekly" { task["weekday"] = source["scheduledWeekday"].clone(); }
            if frequency == "custom_cron" { task["cron"] = json!(cron); }
            if frequency == "once" { (task["one_shot"], task["oneShot"], task["run_at_ms"], task["runAtMs"]) = (json!(true), json!(true), json!(run_at), json!(run_at)); }
            tx.put_module_record(KIND, id, &finish(task, left.iter().find(|task| task["id"] == id), id, now, false, false))?;
            kept.insert(id.to_owned());
            // Pausing the task had switched its source off as well.
            if record["default_enabled"] == false {
                (record["default_enabled"], record["revision"], record["updated_at_ms"]) = (json!(true), json!(revision(&record) + 1), json!(now));
                tx.put_module_record("data_source", id, &record)?;
            }
        }
        // The person had deleted these. Their runs stay in the history.
        for id in left.iter().filter_map(|task| task["id"].as_str()).filter(|id| !kept.contains(*id)) { remove(tx, id)?; }
        for task in tx.list_module_records::<Value>(KIND)? {
            if task["schedule_format"] != "nola.android.scheduled_action.v1" || task.str_non_empty(&["frequency"]).is_some() { continue; }
            let (Some(id), Some(next)) = (task["id"].as_str(), android_schedule(&task, now)) else { continue };
            tx.put_module_record(KIND, id, &finish(next, Some(&task), id, now, false, false))?;
        }
        tx.set_kv(ADOPTED, &json!(true))
    })
}

fn android_schedule(task: &Value, now: i64) -> Option<Value> {
    let kept: Value = serde_json::from_str(task["metadata_json"].as_str()?).ok()?;
    let at = kept.str_or(&["scheduled_time"], "");
    let frequency = Some(kept.str_or(&["frequency"], "none")).filter(|name| *name != "none").unwrap_or("manual");
    let run_at = chrono::DateTime::parse_from_rfc3339(at).ok().filter(|_| frequency == "once").map(|at| at.timestamp_millis());
    let mut next = task.clone();
    for (key, value) in [
        ("format", json!(canonical_automation_format(kept["format"].as_str()))), ("url", kept["url"].clone()),
        ("frequency", json!(frequency)), ("timezone", json!(kept.str_or(&["timezone"], "local"))),
        ("userPrompt", task["execution_spec"]["spec"]["prompt"].clone()), ("cron", kept["cron"].clone()),
        // It counted the days from Monday.
        ("weekday", json!(kept["weekday"].as_i64().filter(|day| (1..=7).contains(day)).map(|day| day % 7 + 1))),
        ("one_shot", json!(frequency == "once")), ("oneShot", json!(frequency == "once")),
        ("run_at_ms", json!(run_at)), ("runAtMs", json!(run_at)),
    ] { next[key] = value; }
    if frequency != "once" && !at.is_empty() { next["time"] = json!(at); }
    // Its time has passed while the old version still had to run it, or it has run.
    if frequency == "once" && run_at.is_none_or(|at| at <= now) { next["enabled"] = json!(false); }
    Some(next)
}

pub(crate) fn response(store: &Store, raw: &Value) -> Value {
    let mut action = project(raw);
    if action["authorizationApproved"] == true {
        let id = action["id"].as_str().unwrap_or_default();
        let active = nola_modules::automations_messaging::active_automation_approved_capabilities(store, id, &action);
        if action["format"] == "script" && !active.iter().any(|domain| domain == "shell") {
            action["authorizationApproved"] = json!(false);
            action["scriptApproved"] = json!(false);
        }
        action["approvedCapabilities"] = json!(active);
    }
    action
}

pub(crate) fn http(store: &Store, id: Option<&str>, op: &str, body: &Value) -> (u16,Value) {
    let expected = body.val_any(&["expectedRevision", "expected_revision"]);
    let created;
    let change = match op {
        "create" => {
            if !body.is_object() { return (400,json!({"error":"invalid_argument"})); }
            if let Err((code,message)) = validate_schedule(body) {
                return (400,json!({"error":code,"message":message}));
            }
            created = project(body);
            Change::Create(&created)
        }
        "patch" => Change::Patch(body.get("definition").unwrap_or(body)),
        "delete" => Change::Delete,
        "authorize" | "approve-script" => Change::Approve {
            script: op == "approve-script",
            enable: body["enable"] == true,
            confirmed: body.bool_any(&["confirmSafety","confirm_safety"]) == Some(true),
            capabilities: body.val_any(&["approvedCapabilities","approved_capabilities"]),
        },
        _ => return (404,json!({"error":"not_found"})),
    };
    match apply(store, id.or_else(|| body.str_non_empty(&["id"])), expected, change) {
        Ok(Value::Bool(true)) => (200,json!({"success":true,"ok":true,"deleted":true,"id":id})),
        Ok(Value::Bool(false)) => (404,json!({"error":"not_found"})),
        Ok(record) => (200,json!({"success":true,"ok":true,"action":response(store, &record)})),
        Err(("revision_conflict",detail)) => (409,serde_json::from_str(&detail).unwrap_or_else(|_|json!({"error":"revision_conflict"}))),
        Err((code,message)) => {
            let status = match code { "not_found" => 404, "storage_error" => 500, _ => 400 };
            (status,json!({"error":code,"message":message}))
        }
    }
}
