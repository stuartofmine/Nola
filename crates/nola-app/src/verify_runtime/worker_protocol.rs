// SPDX-License-Identifier: Apache-2.0
//! Job-scoped RPCs shared by the authenticated Worker HTTP and relay transports.
//! The transport never chooses a conversation or resolves a user interaction.

use super::{
    model, upsert_worker_heartbeat_scoped, worker_question, VerifyWorkerTokenRecord, WorkerScope,
};
use nola_store::Store;
use serde_json::{json, Value};

pub(crate) fn str_vec(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// TLS sessions and authenticated relay peers use the same capability limits.
/// A legacy bearer by itself cannot authorize Windows command execution.
pub(crate) fn worker_heartbeat(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    body: &Value,
    identity_verified: bool,
) -> Result<Value, (&'static str, String)> {
    let max_slots = body["max_slots"].as_u64().unwrap_or(1) as usize;
    let busy_slots = body["busy_slots"].as_u64().unwrap_or(0) as usize;
    let mut scope = body
        .get("task_scope")
        .map(|scope| serde_json::from_value::<WorkerScope>(scope.clone()))
        .transpose()
        .map_err(|_| ("invalid_params", "Unknown worker task scope".to_string()))?
        .unwrap_or_default();
    if worker.os == "windows"
        && (!identity_verified || body["command_sandbox"] != "srt-win-v1" || max_slots != 1)
    {
        if matches!(scope, WorkerScope::Commands) {
            return Err((
                "worker_token_scope_denied",
                "Windows command sandbox unavailable".into(),
            ));
        }
        scope = WorkerScope::Models;
    }
    let (node, cancel_job_ids) = upsert_worker_heartbeat_scoped(
        store,
        worker,
        str_vec(&body["capabilities"]),
        max_slots,
        busy_slots,
        str_vec(&body["lockfile_hashes"]),
        scope,
        body["model_source"].as_str(),
    )?;
    Ok(json!({"ok": true, "node": node, "cancel_job_ids": cancel_job_ids}))
}

pub(crate) enum JobEndpoint<'a> {
    Http { job_id: &'a str, action: &'a str },
    Relay,
}

/// Strip the relay envelope before entering Core. In particular, a worker token
/// or an arbitrary prompt must never become part of a question or model input.
pub(crate) fn dispatch_job_rpc(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    endpoint: JobEndpoint<'_>,
    body: &Value,
) -> Result<Value, (&'static str, String)> {
    let invalid = || ("invalid_params", "Invalid worker job request".to_owned());
    let (job_id, action, relay) = match endpoint {
        JobEndpoint::Http { job_id, action } => (job_id, action, false),
        JobEndpoint::Relay => (
            body["job_id"].as_str().ok_or_else(invalid)?,
            body["kind"]
                .as_str()
                .and_then(|kind| kind.strip_prefix("worker."))
                .ok_or_else(invalid)?,
            true,
        ),
    };
    if job_id.is_empty()
        || job_id.len() > 128
        || !job_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    let lease = body["lease_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)?;
    for key in body
        .as_object()
        .ok_or_else(invalid)?
        .keys()
        .map(String::as_str)
    {
        if key == "lease_id"
            || relay && matches!(key, "kind" | "req_id" | "job_id" | "worker_token")
        {
            continue;
        }
        if !matches!(
            (action, key),
            ("question", "question_id" | "question") | ("model", "model_config")
        ) {
            return Err(invalid());
        }
    }
    match action {
        "question" => {
            let mut args = json!({"lease_id": lease, "question_id": body["question_id"]});
            if let Some(question) = body.get("question") {
                args["question"] = question.clone();
            }
            worker_question(store, worker, job_id, &args)
        }
        "model" if body["model_config"].is_object() => {
            model::host_infer(store, worker, job_id, lease, &body["model_config"])
        }
        _ => Err(invalid()),
    }
}
