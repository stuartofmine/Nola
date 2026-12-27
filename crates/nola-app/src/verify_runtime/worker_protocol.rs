// SPDX-License-Identifier: AGPL-3.0-only
//! Job-scoped RPCs shared by the authenticated Worker HTTP and relay transports.
//! The transport never chooses a conversation or resolves a user interaction.

use super::{
    model, register_worker, worker_question, VerifyWorkerTokenRecord, WorkerScope,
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
    // A delayed stop must never withdraw a newer supervisor, even if it
    // uses the same pairing or registered in the same millisecond.
    if let Some(id) = body.get("withdraw_heartbeat") {
        let id = id.as_str().filter(|s| !s.is_empty())
            .ok_or_else(|| ("invalid_params", "Missing heartbeat ID".to_owned()))?;
        let _guard = super::verify_mutation_guard();
        let withdrawn = store.with_write_tx(|tx| {
            let Some(mut row) = tx.get_module_record::<super::RegisteredNode>(
                super::KIND_VERIFY_NODE, &worker.node_id,
            )? else { return Ok(false); };
            if row.directory.heartbeat_id.as_deref() != Some(id) || !row.belongs_to(worker)
                || !super::authorization_active(&tx.snapshot(), worker)? {
                return Ok(false);
            }
            row.directory = super::Directory::default();
            row.node.ttl_ms = 0;
            row.node.busy_slots = 0;
            tx.put_module_record(super::KIND_VERIFY_NODE, &worker.node_id, &row)?;
            Ok(true)
        }).map_err(super::storage_error)?;
        return Ok(json!({"ok":true,"withdrawn":withdrawn}));
    }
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
    let directory = super::Directory::heartbeat(body)?;
    let heartbeat = directory.heartbeat_id.clone();
    let (node, cancel_job_ids) = register_worker(
        store,
        worker,
        str_vec(&body["capabilities"]),
        max_slots,
        busy_slots,
        str_vec(&body["lockfile_hashes"]),
        scope,
        body["model_source"].as_str(),
        directory,
    )?;
    let mut result = json!({"ok": true, "node": node, "cancel_job_ids": cancel_job_ids,
                            "assignment_protocol":1, "independent_bundles":true});
    if let Some(id) = heartbeat {
        result["heartbeat_id"] = json!(id);
    }
    Ok(result)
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
