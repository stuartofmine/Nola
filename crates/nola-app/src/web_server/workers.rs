// SPDX-License-Identifier: Apache-2.0
//! RFC-001 Authenticated Worker & Verification Control Plane HTTP Routes:
//! - `/api/workers/*`: strictly scoped to `nola_wrk_...` bearer tokens
//! - `/api/verify/*`: host/client control plane (strictly 403 for `nola_wrk_...` tokens)

use std::fs;
use std::path::PathBuf;

use base64::Engine as _;
use nola_store::Store;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::verify_runtime::{
    apply_audited_worker_patch, authenticate_worker_token, cancel_verify_run, complete_worker_job,
    create_verify_run, decide_verify_approval, dispatch_verify_jobs, get_verify_run_snapshot,
    issue_worker_token, list_verify_runs_json, parse_dispatch_specs, pull_next_worker_job,
    record_worker_blob, renew_worker_job, resolve_run_blob_path, summarize_nodes_json,
    upsert_worker_heartbeat, verify_worker_bundle_access, CreateVerifyRunInput,
    VerifyWorkerTokenRecord, WORKER_TOKEN_PREFIX,
};

use super::auth::{header_value, respond_api_json};
use super::static_assets::{percent_decode_path, respond_json};

pub(super) fn extract_worker_bearer(req: &Request) -> Option<String> {
    let raw = header_value(req, "authorization")?.trim();
    let token = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer "))?.trim();
    if token.starts_with(WORKER_TOKEN_PREFIX) {
        Some(token.to_string())
    } else {
        None
    }
}

fn map_verify_err(code: &str) -> u16 {
    match code {
        "not_found" => 404,
        "already_decided" | "epoch_mismatch" | "oid_mismatch" => 409,
        "job_ownership_mismatch" | "worker_token_scope_denied" => 403,
        "payload_too_large" => 413,
        "storage_error" | "internal_error" | "io_error" => 500,
        _ => 400,
    }
}

fn respond_verify_result_api(
    req: Request,
    res: Result<Value, (&'static str, String)>,
    crypto_tok: Option<&str>,
) {
    match res {
        Ok(val) => {
            let _ = respond_api_json(req, 200, &val, crypto_tok);
        }
        Err((code, message)) => {
            let _ = respond_api_json(
                req,
                map_verify_err(code),
                &json!({ "ok": false, "error": code, "message": message }),
                crypto_tok,
            );
        }
    }
}

fn respond_binary_file(req: Request, path: &PathBuf, content_type: &str) {
    match fs::read(path) {
        Ok(bytes) => {
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(200));
            if let Ok(h) = Header::from_bytes(b"Content-Type", content_type.as_bytes()) {
                resp = resp.with_header(h);
            }
            let _ = req.respond(resp);
        }
        Err(e) => {
            let _ = respond_json(
                req,
                404,
                &json!({ "ok": false, "error": "not_found", "message": e.to_string() }),
            );
        }
    }
}

fn str_vec(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn handle_worker_route(
    req: Request,
    store: &Store,
    method: &Method,
    path: &str,
    raw_body: &[u8],
) {
    let Some(token) = extract_worker_bearer(&req) else {
        let _ = respond_json(req, 401, &json!({ "ok": false, "error": "unauthorized_worker" }));
        return;
    };
    let Some(worker) = authenticate_worker_token(store, &token) else {
        let _ = respond_json(req, 401, &json!({ "ok": false, "error": "invalid_worker_token" }));
        return;
    };
    dispatch_authenticated_worker_route(req, store, &worker, method, path, raw_body);
}

fn dispatch_authenticated_worker_route(
    req: Request,
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    method: &Method,
    path: &str,
    raw_body: &[u8],
) {
    let body: Value = serde_json::from_slice(raw_body).unwrap_or_else(|_| json!({}));

    match (method, path) {
        (Method::Post, "/api/workers/heartbeat") => {
            let caps = str_vec(&body["capabilities"]);
            let max_slots = body["max_slots"].as_u64().unwrap_or(1) as usize;
            let busy_slots = body["busy_slots"].as_u64().unwrap_or(0) as usize;
            let lockfile_hashes = str_vec(&body["lockfile_hashes"]);
            let res = upsert_worker_heartbeat(store, worker, caps, max_slots, busy_slots, lockfile_hashes)
                .map(|(node, cancel_job_ids)| {
                    json!({ "ok": true, "node": node, "cancel_job_ids": cancel_job_ids })
                });
            respond_verify_result(req, res);
        }
        (Method::Post, "/api/workers/jobs/pull") => {
            let slot_id = body["slot_id"].as_u64().unwrap_or(0) as usize;
            let lockfile_hashes = str_vec(&body["lockfile_hashes"]);
            let res = pull_next_worker_job(store, worker, slot_id, &lockfile_hashes)
                .map(|job| json!({ "ok": true, "job": job }));
            respond_verify_result(req, res);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/renew") => {
            let job_id = percent_decode_path(
                p.trim_start_matches("/api/workers/jobs/")
                    .trim_end_matches("/renew")
                    .trim_matches('/'),
            );
            let progress = body["progress"].as_str().map(ToString::to_string);
            let res = renew_worker_job(store, worker, &job_id, progress)
                .map(|(job, cancel)| json!({ "ok": true, "job": job, "cancel": cancel }));
            respond_verify_result(req, res);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/blobs") => {
            let job_id = percent_decode_path(
                p.trim_start_matches("/api/workers/jobs/")
                    .trim_end_matches("/blobs")
                    .trim_matches('/'),
            );
            let name = body["name"].as_str().unwrap_or("");
            let content_type = body["content_type"].as_str().unwrap_or("application/octet-stream");
            let bytes = if let Some(b64) = body["data_base64"].as_str() {
                match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = respond_json(
                            req,
                            400,
                            &json!({ "ok": false, "error": "invalid_base64", "message": e.to_string() }),
                        );
                        return;
                    }
                }
            } else if let Some(text) = body["text"].as_str() {
                text.as_bytes().to_vec()
            } else {
                let _ = respond_json(
                    req,
                    400,
                    &json!({ "ok": false, "error": "invalid_params", "message": "data_base64 or text is required" }),
                );
                return;
            };
            let res = record_worker_blob(store, worker, &job_id, name, content_type, &bytes)
                .map(|artifact| json!({ "ok": true, "artifact": artifact }));
            respond_verify_result(req, res);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/complete") => {
            let job_id = percent_decode_path(
                p.trim_start_matches("/api/workers/jobs/")
                    .trim_end_matches("/complete")
                    .trim_matches('/'),
            );
            let status = body["status"].as_str().unwrap_or("completed");
            let exit_code = body["exit_code"].as_i64().map(|v| v as i32);
            let summary = body["summary"].as_str().unwrap_or("").to_string();
            let res = complete_worker_job(store, worker, &job_id, status, exit_code, summary)
                .map(|(job, run)| json!({ "ok": true, "job": job, "run": run }));
            respond_verify_result(req, res);
        }
        (Method::Get, p) if p.starts_with("/api/workers/snaps/") && p.ends_with(".bundle") => {
            let rest = p
                .trim_start_matches("/api/workers/snaps/")
                .trim_end_matches(".bundle");
            let Some((run_id_raw, epoch_raw)) = rest.split_once('/') else {
                let _ = respond_json(req, 400, &json!({ "ok": false, "error": "invalid_bundle_path" }));
                return;
            };
            let run_id = percent_decode_path(run_id_raw);
            let Ok(epoch) = epoch_raw.parse::<u32>() else {
                let _ = respond_json(req, 400, &json!({ "ok": false, "error": "invalid_epoch" }));
                return;
            };
            match verify_worker_bundle_access(store, worker, &run_id, epoch) {
                Ok(bundle_path) => respond_binary_file(req, &bundle_path, "application/octet-stream"),
                Err((code, message)) => {
                    let _ = respond_json(
                        req,
                        map_verify_err(code),
                        &json!({ "ok": false, "error": code, "message": message }),
                    );
                }
            }
        }
        _ => {
            let _ = respond_json(req, 404, &json!({ "ok": false, "error": "worker_route_not_found" }));
        }
    }
}

fn respond_verify_result(req: Request, res: Result<Value, (&'static str, String)>) {
    respond_verify_result_api(req, res, None);
}

pub(super) fn handle_verify_control_route(
    req: Request,
    store: &Store,
    default_workspace: &PathBuf,
    method: &Method,
    path: &str,
    body: &Value,
    crypto_tok: Option<&str>,
) {
    match (method, path) {
        (Method::Post, "/api/verify/tokens") => {
            let node_id = body["node_id"].as_str().unwrap_or("");
            let os = body["os"].as_str().unwrap_or("");
            let caps = str_vec(&body["allowed_caps"]);
            let res = issue_worker_token(store, node_id, os, caps)
                .map(|(token, record)| json!({ "ok": true, "token": token, "record": record }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Get, "/api/verify/nodes") => {
            let _ = respond_api_json(req, 200, &summarize_nodes_json(store), crypto_tok);
        }
        (Method::Get, "/api/verify/runs") => {
            let conv = req
                .url()
                .split_once('?')
                .and_then(|(_, q)| {
                    q.split('&').find_map(|pair| {
                        let (k, v) = pair.split_once('=')?;
                        (k == "conversation_id").then(|| percent_decode_path(v))
                    })
                });
            let _ = respond_api_json(req, 200, &list_verify_runs_json(store, conv.as_deref()), crypto_tok);
        }
        (Method::Post, "/api/verify/runs") => {
            let specs = match parse_dispatch_specs(&body["specs"]) {
                Ok(s) => s,
                Err(e) => {
                    respond_verify_result_api(req, Err(e), crypto_tok);
                    return;
                }
            };
            let repo_root = body["repo_root"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(|| default_workspace.clone());
            let sandbox_path = body["sandbox_path"].as_str().map(PathBuf::from);
            let input = CreateVerifyRunInput {
                conversation_id: body["conversation_id"]
                    .as_str()
                    .unwrap_or("default")
                    .to_string(),
                repo_root,
                sandbox_path,
                specs,
                current_depth: body["current_depth"].as_u64().unwrap_or(0) as u8,
                max_depth: body["max_depth"].as_u64().unwrap_or(1) as u8,
                remaining_budget_usd: body["remaining_budget_usd"].as_f64().unwrap_or(1.0),
                lockfile_hash: body["lockfile_hash"].as_str().map(ToString::to_string),
            };
            let res = create_verify_run(store, input)
                .map(|(run, jobs)| json!({ "ok": true, "run": run, "jobs": jobs }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Get, p) if p.starts_with("/api/verify/runs/") && !p[17..].contains('/') => {
            let run_id = percent_decode_path(p.trim_start_matches("/api/verify/runs/"));
            respond_verify_result_api(req, get_verify_run_snapshot(store, &run_id), crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/dispatch") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/verify/runs/")
                    .trim_end_matches("/dispatch")
                    .trim_matches('/'),
            );
            let specs = match parse_dispatch_specs(&body["specs"]) {
                Ok(s) => s,
                Err(e) => {
                    respond_verify_result_api(req, Err(e), crypto_tok);
                    return;
                }
            };
            let res = dispatch_verify_jobs(
                store,
                &run_id,
                specs,
                body["current_depth"].as_u64().unwrap_or(0) as u8,
                body["max_depth"].as_u64().unwrap_or(1) as u8,
                body["remaining_budget_usd"].as_f64().unwrap_or(1.0),
                body["lockfile_hash"].as_str().map(ToString::to_string),
            )
            .map(|(run, jobs)| json!({ "ok": true, "run": run, "jobs": jobs }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/cancel") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/verify/runs/")
                    .trim_end_matches("/cancel")
                    .trim_matches('/'),
            );
            let res = cancel_verify_run(store, &run_id)
                .map(|(run, cancelled_jobs)| json!({ "ok": true, "run": run, "cancelled_jobs": cancelled_jobs }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/approve") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/verify/runs/")
                    .trim_end_matches("/approve")
                    .trim_matches('/'),
            );
            let epoch = body["epoch"].as_u64().unwrap_or(1) as u32;
            let expected_oid = body["oid"].as_str().unwrap_or("");
            let action = body["action"].as_str().unwrap_or("APPROVE");
            let feedback = body["feedback"].as_str().unwrap_or("").to_string();
            let actor = body["actor"].as_str().unwrap_or("client").to_string();
            let res = decide_verify_approval(store, &run_id, epoch, expected_oid, action, feedback, actor)
                .map(|(approval, run)| json!({ "ok": true, "approval": approval, "run": run }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/apply-patch") => {
            let rest = p
                .trim_start_matches("/api/verify/runs/")
                .trim_end_matches("/apply-patch");
            let Some((run_id_raw, job_id_raw)) = rest.split_once("/jobs/") else {
                let _ = respond_api_json(req, 400, &json!({ "ok": false, "error": "invalid_apply_patch_path" }), crypto_tok);
                return;
            };
            let run_id = percent_decode_path(run_id_raw);
            let job_id = percent_decode_path(job_id_raw.trim_matches('/'));
            let blob_name = body["blob_name"].as_str().unwrap_or("fix.patch");
            let res = apply_audited_worker_patch(store, &run_id, &job_id, blob_name)
                .map(|touched| json!({ "ok": true, "touched_paths": touched }));
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Get, p) if p.starts_with("/api/verify/runs/") && p.contains("/blobs/") => {
            let rest = p.trim_start_matches("/api/verify/runs/");
            let Some((run_id_raw, blob_rest)) = rest.split_once("/blobs/") else {
                let _ = respond_json(req, 400, &json!({ "ok": false, "error": "invalid_blob_path" }));
                return;
            };
            let Some((job_id_raw, name_raw)) = blob_rest.split_once('/') else {
                let _ = respond_json(req, 400, &json!({ "ok": false, "error": "invalid_blob_path" }));
                return;
            };
            let run_id = percent_decode_path(run_id_raw);
            let job_id = percent_decode_path(job_id_raw);
            let name = percent_decode_path(name_raw);
            match resolve_run_blob_path(store, &run_id, &job_id, &name) {
                Ok(blob_path) => {
                    let lower = name.to_ascii_lowercase();
                    let ct = if lower.ends_with(".png") {
                        "image/png"
                    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                        "image/jpeg"
                    } else if lower.ends_with(".webp") {
                        "image/webp"
                    } else if lower.ends_with(".patch") || lower.ends_with(".diff") {
                        "text/x-diff; charset=utf-8"
                    } else if lower.ends_with(".log") || lower.ends_with(".txt") {
                        "text/plain; charset=utf-8"
                    } else {
                        "application/octet-stream"
                    };
                    respond_binary_file(req, &blob_path, ct);
                }
                Err((code, message)) => {
                    let _ = respond_json(
                        req,
                        map_verify_err(code),
                        &json!({ "ok": false, "error": code, "message": message }),
                    );
                }
            }
        }
        _ => {
            let _ = respond_json(req, 404, &json!({ "ok": false, "error": "verify_route_not_found" }));
        }
    }
}
