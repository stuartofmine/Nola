// SPDX-License-Identifier: AGPL-3.0-only
//! How the runs of a task went, as every client shows it. `nola_modules::scheduler`
//! writes down what came of a run. This module says it in the language of the reader.

use nola_store::Store;
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;

/// What came of a piece of work, in the few words that a person tells apart.
pub(crate) fn status(raw: &str, failure_code: Option<&str>) -> &'static str {
    match raw.to_ascii_lowercase().as_str() {
        "running" | "in_progress" | "verifying" => "running",
        "queued" | "pending" => "queued",
        "waiting" | "waiting_input" | "waiting_for_input" | "needs_response" | "needs_user" => "waiting",
        "paused" => "paused",
        "skipped" => "skipped",
        "cancelled" | "canceled" | "stopped" => "cancelled",
        "incomplete" | "interrupted" => "incomplete",
        "blocked" => "blocked",
        "failed" | "error" | "launch_failed" if failure_code == Some("approval_required") => "blocked",
        "failed" | "error" | "launch_failed" => "failed",
        _ => "completed",
    }
}

pub(crate) fn went_wrong(status: &str) -> bool { matches!(status, "failed" | "blocked" | "incomplete") }

/// Adds what a card says about its task: when it runs, and how its last run went or that one goes on.
pub(crate) fn describe_tasks<'a>(store: &Store, tasks: impl IntoIterator<Item = &'a mut Value>, locale: TuiLocale, zone: Option<&str>) {
    // A device holds a claim on its run, and a claim that ran out says nothing.
    let now = nola_types::now_ms();
    let mut running = store.unfinished_automation_runs().unwrap_or_default();
    running.retain(|run| run["lease_until_ms"].as_i64().is_none_or(|end| end >= now));
    for task in tasks {
        task["scheduleText"] = json!(crate::automation_schedule::schedule_text(task, locale, zone));
        if let Some(run) = running.iter().find(|run| run["automation_id"] == task["id"]) {
            let id = run.str_or(&["id"], "");
            let chat = run.str_non_empty(&["session_id"]).map_or_else(|| crate::daemon::automation_run::conversation_for(id), str::to_owned);
            task["latestResult"] = json!({
                "resultId": id, "runId": id, "conversationId": chat, "status": "running",
                "createdAt": crate::web_api::ms_to_rfc3339(run.i64_any(&["started_at_ms", "created_at_ms"]).unwrap_or_default()),
            });
        }
        let result = &mut task["latestResult"];
        if !result.is_object() { continue; }
        let now = status(result.str_or(&["status"], ""), result.str_any(&["failureCode"]));
        result["status"] = json!(now);
        result["statusText"] = json!(locale.run_status(now));
        if went_wrong(now) { result["previewText"] = json!(crate::reasons::explain(result.str_or(&["previewText"], ""), locale)); }
    }
}
