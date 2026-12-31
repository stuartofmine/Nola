// SPDX-License-Identifier: AGPL-3.0-only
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
    ControlDispatch,
    pairing, pair_code::Invite, prepare_scoped_worker_token,
    apply_audited_worker_patch, authenticate_worker_token, cancel_selected_run, complete_worker_job,
    create_verify_run, decide_verify_approval, dispatch_selected_run, verify_run_for_reader,
    issue_scoped_worker_token, try_list_verify_runs_json, pull_worker_job_scoped,
    record_worker_blob, renew_worker_job, resolve_run_blob_path, try_summarize_nodes_json,
    verify_worker_bundle_access, CreateVerifyRunInput,
    VerifySelection, VerifyWorkerTokenRecord, WORKER_TOKEN_PREFIX,
};
use crate::verify_runtime::worker_protocol::{dispatch_job_rpc, str_vec, worker_heartbeat, JobEndpoint};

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
        "invalid_phase" | "stale_lease" | "already_decided" | "epoch_mismatch" | "oid_mismatch" => 409,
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
            let message = crate::reasons::explain(&message, super::reader_locale(&req));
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

pub(super) fn handle_worker_route(
    req: Request,
    store: &Store,
    method: &Method,
    path: &str,
    raw_body: &[u8],
    fingerprint:Option<&str>,
) {
    if !req.secure() && !req.remote_addr().is_some_and(|addr|addr.ip().is_loopback()) {
        let _=respond_json(req,403,&json!({"error":"worker_tls_required"}));
        return;
    }
    if method == &Method::Post {
        if let Some(id) = path.strip_prefix("/api/workers/jobs/").and_then(|s|s.strip_suffix("/runner")) {
            let ticket = header_value(&req,"authorization").and_then(|v|v.strip_prefix("Bearer ")).unwrap_or_default();
            let body:Value = serde_json::from_slice(raw_body).unwrap_or_default();
            let res=crate::verify_runtime::model::redeem_ticket(store,id,ticket,&body["model_config"],req.secure(),req.remote_addr().is_some_and(|a|a.ip().is_loopback()),body["proof"].as_str());
            match res {
                Ok(val) => {
                    let bytes=zeroize::Zeroizing::new(serde_json::to_vec(&val).unwrap_or_default());
                    let response=Response::new(StatusCode(200),vec![],bytes.as_slice(),Some(bytes.len()),None)
                        .with_header(Header::from_bytes("Content-Type","application/json").unwrap())
                        .with_header(Header::from_bytes("Cache-Control","no-store").unwrap());
                    let _=req.respond(response);
                }
                Err(e)=>respond_verify_result(req,Err(e)),
            }
            return;
        }
    }
    let Some(token) = extract_worker_bearer(&req) else {
        let _ = respond_json(req, 401, &json!({ "ok": false, "error": "unauthorized_worker" }));
        return;
    };
    let (token,session)=token.split_once('.').unwrap_or((&token,""));
    let Some(worker) = authenticate_worker_token(store, token) else {
        let _ = respond_json(req, 401, &json!({ "ok": false, "error": "invalid_worker_token" }));
        return;
    };
    // An invitation issued for a relay peer must prove that pairing at the
    // bridge. Its embedded token alone is not a separate LAN credential.
    match store.with_read_snapshot(crate::relay::worker_token_ids) {
        Ok(ids) if !ids.contains(&worker.token_id) => {}
        Ok(_) => {
            let _ = respond_json(req, 403, &json!({"ok": false, "error": "worker_token_scope_denied"}));
            return;
        }
        Err(_) => {
            let _ = respond_json(req, 503, &json!({"ok": false, "error": "storage_error"}));
            return;
        }
    }
    if worker.secure_source.is_some() {
        if req.secure() && method==&Method::Post && path=="/api/workers/session" {
            let body=serde_json::from_slice(raw_body).unwrap_or(Value::Null);
            if let Some(response)=fingerprint.and_then(|cert|pairing::session(store,&worker,&body,cert)){
                let _=respond_json(req,200,&response);
            }else{let _=respond_json(req,403,&json!({"error":"worker_identity_denied"}));}
            return;
        }
        if !req.secure() || !pairing::authenticated(store,&worker,session) {
            let _=respond_json(req,403,&json!({"error":"worker_identity_required"}));
            return;
        }
    }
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
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/bind") && req.secure() => {
            let id=p.trim_start_matches("/api/workers/jobs/").trim_end_matches("/bind");
            respond_verify_result(req,crate::verify_runtime::model::bind_runner(store,worker,id,&body));
        }
        (Method::Post, "/api/workers/heartbeat") => {
            let result = worker_heartbeat(store, worker, &body, worker.secure_source.is_some());
            respond_verify_result(req, result);
        }
        (Method::Post, "/api/workers/jobs/pull") => {
            let source=body["model_source"].as_str();
            if (source==Some("delegated") && (!req.secure() || worker.secure_source.as_deref()!=source || body["runner_protocol"]!=3 || body["lease_protocol"]!=2))
                || (worker.secure_source.is_some() && worker.secure_source.as_deref()!=source) {
                let _=respond_json(req,403,&json!({"error":"worker_token_scope_denied"}));
                return;
            }
            let slot_id = body["slot_id"].as_u64().unwrap_or(0) as usize;
            let lockfile_hashes = str_vec(&body["lockfile_hashes"]);
            let res = pull_worker_job_scoped(
                store, worker, slot_id, &lockfile_hashes, body["lease_protocol"] == 2,
                body["model_source"].as_str(), body["task_scope"].as_str().unwrap_or("all"),
                body["question_protocol"] == 1,
                body["assignment_protocol"] == 1,
            )
                .and_then(|job| {
                    let mut payload=crate::verify_runtime::model::pull_payload(store,job);
                    if matches!(body["runner_protocol"].as_u64(),Some(1..=3)) {
                        crate::verify_runtime::model::issue_ticket(store,&mut payload)?;
                    }
                    Ok(payload)
                });
            respond_verify_result(req, res);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/")
            && (p.ends_with("/model") || p.ends_with("/question")) => {
            let (job_id, action) = p["/api/workers/jobs/".len()..].rsplit_once('/').unwrap_or_default();
            let result = dispatch_job_rpc(store, worker, JobEndpoint::Http { job_id, action }, &body);
            respond_verify_result(req, result);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/renew") => {
            let job_id = percent_decode_path(
                p.trim_start_matches("/api/workers/jobs/")
                    .trim_end_matches("/renew")
                    .trim_matches('/'),
            );
            let progress = body["progress"].as_str().map(ToString::to_string);
            let res = renew_worker_job(store, worker, body["lease_id"].as_str(), &job_id, progress)
                .map(|(job, cancel)| json!({ "ok": true, "job": job.receipt(), "cancel": cancel }));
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
            let res = record_worker_blob(store, worker, body["lease_id"].as_str(), &job_id, name, content_type, &bytes)
                .map(|artifact| json!({ "ok": true, "artifact": artifact }));
            respond_verify_result(req, res);
        }
        (Method::Post, p) if p.starts_with("/api/workers/jobs/") && p.ends_with("/complete") => {
            let job_id = percent_decode_path(
                p.trim_start_matches("/api/workers/jobs/")
                    .trim_end_matches("/complete")
                    .trim_matches('/'),
            );
            let status = body["status"].as_str().unwrap_or("failed");
            let exit_code = body["exit_code"].as_i64().and_then(|v| i32::try_from(v).ok());
            let summary = body["summary"].as_str().unwrap_or("").to_string();
            let res = complete_worker_job(store, worker, body["lease_id"].as_str(), &job_id, status, exit_code, summary)
                .map(|(job, run)| json!({ "ok": true, "job": job.receipt(), "run": run }));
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
    // This response goes to the runner. Keep its allowlisted reasons stable
    // until the worker has checked them and can present them to the reader.
    let (status, value) = match res {
        Ok(value) => (200, value),
        Err((code, message)) => (map_verify_err(code), json!({"ok":false,"error":code,"message":message})),
    };
    let no_store = Header::from_bytes("Cache-Control", "no-store").unwrap();
    let _ = super::auth::respond_api_json_with_headers(req, status, &value, vec![no_store], None);
}

pub(super) fn handle_verify_control_route(
    req: Request,
    state: &super::WebServerState,
    method: &Method,
    path: &str,
    body: &Value,
    crypto_tok: Option<&str>,
) {
    let store = &state.store;
    let tls = &state.worker_tls;
    let relay_bridge = &state.relay_bridge;
    let default_workspace = &state.suite.workspace_root;
    match (method, path) {
        (Method::Get, "/api/verify/tokens") => {
            let result = tls.invite.lock()
                .map_err(|_| ("internal_error", "Pairing unavailable".into()))
                .and_then(|slot| pairing::list(store, slot.as_ref()));
            respond_verify_result_api(req, result, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/tokens/") && p.ends_with("/revoke") => {
            let id = p.trim_start_matches("/api/verify/tokens/").trim_end_matches("/revoke");
            let result = (|| {
                let mut slot = tls.invite.lock().map_err(|_| ("internal_error", "Pairing unavailable".to_string()))?;
                if let Some(pending) = slot.as_ref().filter(|item| item.id() == id) {
                    pending.retire(store)?;
                    *slot = None;
                    return Ok(json!({"ok": true}));
                }
                drop(slot);
                pairing::revoke(store, id)
            })();
            respond_verify_result_api(req, result, crypto_tok);
        }
        (Method::Post, "/api/verify/tokens") => {
            let node_id = body["node_id"].as_str().unwrap_or("");
            let os = body["os"].as_str().unwrap_or("");
            let caps = str_vec(&body["allowed_caps"]);
            let secure = body.get("runner_protocol").is_some() || body.get("model_source").is_some();
            let source = body["model_source"].as_str();
            let res = (|| {
                let expected_proto = if source == Some("delegated") { 3 } else { 2 };
                let info = if secure {
                    let proto_ok = body.get("runner_protocol").is_none()
                        || body["runner_protocol"] == expected_proto;
                    if !proto_ok || !matches!(source, Some("worker" | "host" | "delegated")) {
                        return Err(("invalid_params", "Unsupported pairing protocol".into()));
                    }
                    if !req.secure() && !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback()) && crypto_tok.is_none() {
                        return Err(("worker_token_scope_denied", "Pair on the host or over an encrypted control connection".into()));
                    }
                    tls.start(store).map_err(|_| ("internal_error", "Worker TLS unavailable".into()))?
                } else { Value::Null };
                let mut data = if secure && body["pairing_method"] == "code_v1" {
                    let (token, record) = prepare_scoped_worker_token(node_id, os, caps, source.map(str::to_owned))?;
                    let invite = Invite::new(token, info["certificate"].as_str().unwrap_or_default(), record.clone())
                        .ok_or(("internal_error", "Pairing unavailable".to_string()))?;
                    let expires_at_sec = (nola_types::now_ms() / 1000) + 300;
                    let tls_host = info["host"].as_str().map(str::trim).filter(|s| !s.is_empty());
                    let tls_port = info["port"].as_u64().unwrap_or(0);
                    let address = tls_host.filter(|_| tls_port > 0).map(|h| {
                        let bare = h.trim_start_matches('[').trim_end_matches(']');
                        if bare.contains(':') { format!("[{bare}]:{tls_port}") } else { format!("{bare}:{tls_port}") }
                    });
                    let local_only = match address.as_deref() {
                        Some(a) => a.starts_with("127.") || a.starts_with("[::1]:") || a.starts_with("0.0.0.0:") || a.starts_with("[::]:"),
                        None => tls.is_loopback(),
                    };
                    let worker_command = address.as_deref().zip(source).map(|(addr, src)| {
                        format!("nola worker --pair {addr} --model-source {src}")
                    });
                    let mut data = json!({
                        "ok": true,
                        "code": invite.code(),
                        "record": record,
                        "expires_at_sec": expires_at_sec,
                        "local_only": local_only,
                    });
                    if let Some(addr) = address { data["address"] = json!(addr); }
                    if let Some(cmd) = worker_command { data["worker_command"] = json!(cmd); }
                    let mut slot = tls.invite.lock().map_err(|_| ("internal_error", "Pairing unavailable".to_string()))?;
                    if let Some(old) = slot.as_ref() {
                        old.retire(store)?;
                    }
                    *slot = Some(invite);
                    data
                } else {
                    let (token, record) = issue_scoped_worker_token(store, node_id, os, caps, source.map(str::to_owned))?;
                    json!({"ok": true, "token": token, "record": record})
                };
                if secure { data["tls"] = info; }
                Ok(data)
            })();
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Get, "/api/verify/nodes") => {
            let sharing = !state.loopback || state.tailcat.ingress || relay_bridge.is_connected();
            let result = try_summarize_nodes_json(store, sharing, &state.conversation_runtime);
            respond_verify_result_api(req, result, crypto_tok);
        }
        (Method::Get, "/api/verify/runs") => {
            let conv = req
                .url()
                .split_once('?')
                .and_then(|(_, q)| {
                    q.split('&').find_map(|pair| {
                        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                        (k == "conversation_id").then(|| percent_decode_path(v))
                    })
                });
            let runs = try_list_verify_runs_json(store, conv.as_deref(), super::reader_locale(&req));
            respond_verify_result_api(req, runs, crypto_tok);
        }
        (Method::Post, "/api/verify/runs") => {
            let dispatch = match ControlDispatch::parse(body) {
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
            if nola_engine::policy::is_sensitive_path(&repo_root.to_string_lossy()).is_some()
                || sandbox_path
                    .as_ref()
                    .is_some_and(|sp| nola_engine::policy::is_sensitive_path(&sp.to_string_lossy()).is_some())
            {
                respond_verify_result_api(
                    req,
                    Err((
                        "sensitive_local_path_forbidden",
                        "access to sensitive local path is forbidden".into(),
                    )),
                    crypto_tok,
                );
                return;
            }
            let input = CreateVerifyRunInput {
                conversation_id: body["conversation_id"]
                    .as_str()
                    .unwrap_or("default")
                    .to_string(),
                repo_root,
                sandbox_path,
                specs: dispatch.specs,
                current_depth: dispatch.current_depth,
                max_depth: dispatch.max_depth,
                remaining_budget_usd: dispatch.remaining_budget_usd,
                lockfile_hash: dispatch.lockfile_hash,
            };
            let res = create_verify_run(store, input).map(|(run, jobs)| {
                relay_bridge.notify_verify_dispatch(&run.run_id, run.epoch);
                json!({ "ok": true, "run": run, "jobs": jobs })
            });
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Get, p) if p.starts_with("/api/verify/runs/") && !p[17..].contains('/') => {
            let run_id = percent_decode_path(p.trim_start_matches("/api/verify/runs/"));
            let run = verify_run_for_reader(store, &run_id, super::reader_locale(&req));
            respond_verify_result_api(req, run, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/dispatch") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/verify/runs/")
                    .trim_end_matches("/dispatch")
                    .trim_matches('/'),
            );
            let dispatch = match ControlDispatch::parse(body) {
                Ok(s) => s,
                Err(e) => {
                    respond_verify_result_api(req, Err(e), crypto_tok);
                    return;
                }
            };
            let res = dispatch_selected_run(
                store,
                VerifySelection { id: &run_id, fields: &body },
                dispatch,
            )
            .map(|(run, jobs)| {
                relay_bridge.notify_verify_dispatch(&run.run_id, run.epoch);
                json!({ "ok": true, "run": run, "jobs": jobs })
            });
            respond_verify_result_api(req, res, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/verify/runs/") && p.ends_with("/cancel") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/verify/runs/")
                    .trim_end_matches("/cancel")
                    .trim_matches('/'),
            );
            let res = cancel_selected_run(store, VerifySelection { id: &run_id, fields: &body })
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
            let action = body["action"].as_str().unwrap_or("");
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
