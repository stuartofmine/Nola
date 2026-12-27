// SPDX-License-Identifier: AGPL-3.0-only
//! CLI and macOS NDJSON bridge adapter for external model configuration import.

use crate::json_args::JsonValueExt;
use super::*;

pub(crate) use crate::model_import::{
    extract_import_candidates_from_path, extract_import_candidates_with_options,
    ExtractedImportCandidate,
};

fn candidate_preview_json(c: &ExtractedImportCandidate) -> Value {
    json!({
        "id": c.connection_id,
        "source": c.source,
        "endpoint": c.endpoint,
        "protocol": c.protocol,
        "models": c.models,
        "has_api_key": c.secret.is_some()
    })
}

fn bridge_err(request_id: &Option<String>, error: impl Into<Value>) -> Value {
    json!({
        "type": "error",
        "request_id": request_id,
        "error": error.into()
    })
}

fn import_input(c: &ExtractedImportCandidate, store_secret: bool) -> Value {
    json!({"id":c.connection_id,"display_name":c.display_name,"base_url":c.endpoint,
        "protocols":[c.protocol],"source":c.source,"source_id":c.connection_id,"enabled":true,
        "api_key":if store_secret { c.secret.as_deref() } else { None }})
}

pub(super) fn commit_import_candidates(
    store: &Store, candidates: &[ExtractedImportCandidate], store_secrets: bool,
) -> Result<Vec<String>, String> {
    let mut imported = Vec::new();
    for c in candidates {
        let mut input = import_input(c, store_secrets);
        if c.endpoint.trim().is_empty() {
            let cfg = load_active_config(store);
            let Some(existing) = cfg.llm.connections.iter().find(|v| v.id == c.connection_id) else { continue };
            input["base_url"] = json!(existing.endpoint);
        }
        let payload = json!({"input":input,"models":c.models,"enable_models":true});
        let saved = crate::model_control::connections::save(store, &payload, &Value::Null, true).map_err(|(_, e)| e)?;
        imported.push(saved["id"].as_str().unwrap_or(&c.connection_id).to_owned());
    }
    Ok(imported)
}

pub(super) fn candidate_to_mac_import_json(
    cand: &ExtractedImportCandidate,
    existing_rev: Option<i64>,
    existing_account_id: Option<&str>,
) -> Value {
    let models: Vec<Value> = cand
        .models
        .iter()
        .map(|mid| {
            json!({
                "model_id": mid,
                "display_name": mid,
                "protocol": cand.protocol,
                "context_window": Value::Null,
                "output_limit": Value::Null,
                "modalities": ["text"],
                "reasoning_levels": [],
                "summary_supported": Value::Null,
                "execution_capabilities": Value::Null
            })
        })
        .collect();
    let issue = cand.issue.clone().or_else(|| {
        cand.endpoint
            .trim()
            .is_empty()
            .then(|| "Missing base URL".to_string())
    });
    json!({
        "candidate_id": cand.candidate_id,
        "connection": {
            "id": cand.connection_id,
            "display_name": cand.display_name,
            "base_url": cand.endpoint,
            "protocols": [cand.protocol],
            "account_id": existing_account_id.map(|s| json!(s)).unwrap_or(Value::Null),
            "source": cand.source,
            "source_id": cand.connection_id,
            "enabled": true
        },
        "models": models,
        "credential_status": cand.credential_status,
        "issue": issue,
        "existing_revision": existing_rev
    })
}

fn read_handshake_frame(
    reader: &mut BufReader<io::Stdin>,
    expected_type: &str,
    expected_nonce: &str,
) -> Result<Value, String> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => Err(format!("stdin closed awaiting {expected_type}")),
        Ok(_) => {
            let frame = serde_json::from_str::<Value>(line.trim())
                .map_err(|_| format!("malformed {expected_type} JSON frame"))?;
            if frame.str_any(&["type"]) == Some(expected_type)
                && frame.str_any(&["nonce"]) == Some(expected_nonce)
            {
                Ok(frame)
            } else {
                Err(format!("invalid {expected_type} handshake frame"))
            }
        }
        Err(e) => Err(format!("{expected_type} IO error: {e}")),
    }
}

pub(super) fn handle_model_import_bridge_cmd(
    store: &Store,
    suite: &ModulesSuite,
    args: &[String],
) -> Result<u8, String> {
    let mut cli_op: Option<String> = None;
    let mut cli_source: Option<String> = None;
    let mut cli_path: Option<String> = None;
    let mut cli_plan_id: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--operation" | "--op" => {
                i += 1;
                cli_op = args.get(i).cloned();
            }
            "--source" => {
                i += 1;
                cli_source = args.get(i).cloned();
            }
            "--path" => {
                i += 1;
                cli_path = args.get(i).cloned();
            }
            "--plan-id" => {
                i += 1;
                cli_plan_id = args.get(i).cloned();
            }
            other if !other.starts_with('-') && cli_op.is_none() => {
                cli_op = Some(other.to_string());
            }
            _ => {}
        }
        i += 1;
    }

    // One-shot CLI mode when explicit CLI operation or terminal stdin
    if cli_op.is_some() || io::stdin().is_terminal() {
        let operation = cli_op.as_deref().unwrap_or("discover").to_ascii_lowercase();
        let src_name = cli_source.unwrap_or_else(|| "open_code".to_string());
        let response = match operation.as_str() {
            "plan" => {
                let candidates = match cli_path {
                    Some(ref p) => extract_import_candidates_from_path(p, &src_name)?,
                    None => Vec::new(),
                };
                let plan_id = new_id();
                let cand_json: Vec<Value> = candidates.iter().map(candidate_preview_json).collect();
                let plan = json!({
                    "ok": true,
                    "operation": "plan",
                    "plan_id": plan_id,
                    "source": src_name,
                    "path": cli_path,
                    "candidates": cand_json,
                    "expires_at_ms": now_ms().saturating_add(300_000)
                });
                let _ = store.set_kv(&format!("model_import_plan:{plan_id}"), &plan);
                plan
            }
            "commit" => {
                let raw_cands: Vec<Value> = cli_plan_id
                    .as_deref()
                    .and_then(|pid| store.get_kv(&format!("model_import_plan:{pid}")).ok().flatten())
                    .and_then(|v| v.arr_any(&["candidates"]).cloned())
                    .unwrap_or_default();
                let extracted: Vec<ExtractedImportCandidate> = raw_cands
                    .iter()
                    .map(|c| ExtractedImportCandidate {
                        candidate_id: new_id(),
                        connection_id: c.str_any(&["id"])
                            .unwrap_or("")
                            .to_string(),
                        display_name: c.str_any(&["name", "id"])
                            .unwrap_or("imported")
                            .to_string(),
                        source: src_name.clone(),
                        endpoint: c.str_any(&["endpoint", "base_url"])
                            .unwrap_or("")
                            .to_string(),
                        protocol: c.str_any(&["protocol"])
                            .unwrap_or("chat_completions")
                            .to_string(),
                        models: c.arr_any(&["models"])
                            .map(|a| {
                                a.iter()
                                    .filter_map(|m| m.as_str().map(ToString::to_string))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        secret: None,
                        credential_status: "missing".into(),
                        issue: None,
                    })
                    .collect();
                let imported_ids = commit_import_candidates(store, &extracted, false)?;
                json!({
                    "ok": true,
                    "operation": "commit",
                    "plan_id": cli_plan_id,
                    "imported": imported_ids.len(),
                    "connection_ids": imported_ids
                })
            }
            _ => {
                let mut candidates = Vec::new();
                let mut checked_paths = Vec::new();
                let targets: Vec<(String, String)> = if let Some(ref p) = cli_path {
                    vec![(src_name.clone(), p.clone())]
                } else {
                    let home = default_home_dir();
                    [
                        ("open_code", home.join(".config/opencode/opencode.json")),
                        ("nola", home.join(".nola/config.jsonc")),
                    ]
                    .into_iter()
                    .filter(|(_, p)| p.is_file())
                    .map(|(s, p)| (s.to_string(), p.display().to_string()))
                    .collect()
                };
                for (sname, ps) in targets {
                    checked_paths.push(ps.clone());
                    if let Ok(found) = extract_import_candidates_from_path(&ps, &sname) {
                        candidates.extend(found.iter().map(candidate_preview_json));
                    }
                }
                json!({
                    "ok": true,
                    "operation": "discover",
                    "source": src_name,
                    "checked_paths": checked_paths,
                    "candidates": candidates
                })
            }
        };
        emit_compact_json_line(&response);
        return Ok(0);
    }

    // Long-lived NDJSON line-by-line bridge loop (zero EOF deadlock for macOS `MacModelImportBridge`)
    let mut reader = BufReader::new(io::stdin());
    let mut pending_probe = None;
    let mut plans: BTreeMap<String, (bool, Vec<ExtractedImportCandidate>)> = BTreeMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("model-import-bridge stdin read error: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frame: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                emit_compact_json_line(&json!({
                    "type": "error",
                    "error": format!("invalid JSON frame: {e}")
                }));
                continue;
            }
        };

        let request_id = frame.str_any(&["request_id"])
            .map(ToString::to_string);
        let msg_type = frame.str_any(&["type", "operation", "action"])
            .unwrap_or("discover")
            .trim()
            .to_ascii_lowercase();
        let req = frame.get("request").unwrap_or(&frame);

        let reply: Value = match msg_type.as_str() {
            "plan" => {
                let src_name = req.str_any(&["source"])
                    .unwrap_or("open_code")
                    .to_string();
                let include_credentials = req.bool_any(&["include_credentials"])
                    .unwrap_or(false);
                let allow_environment = req.bool_any(&["allow_environment"])
                    .unwrap_or(false);
                let credential_path = req.str_any(&["credential_path"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match req.str_any(&["path"]) {
                    Some(p) => match extract_import_candidates_with_options(
                        p,
                        &src_name,
                        credential_path,
                        include_credentials,
                        allow_environment,
                    ) {
                        Ok(candidates) => {
                            let plan_id = new_id();
                            let active_cfg = load_active_config(store);
                            let mac_cands: Vec<Value> = candidates
                                .iter()
                                .map(|c| {
                                    let existing_rec = suite
                                        .get_record::<Value>("model_connection", &c.connection_id)
                                        .ok()
                                        .flatten();
                                    let existing_rev = existing_rec
                                        .as_ref()
                                        .and_then(|r| r.i64_any(&["revision"]))
                                        .or_else(|| {
                                            active_cfg
                                                .llm
                                                .connections
                                                .iter()
                                                .any(|ex| ex.id == c.connection_id)
                                                .then_some(1i64)
                                        });
                                    let existing_acct_id = existing_rec
                                        .as_ref()
                                        .and_then(|r| r.str_any(&["account_id"]))
                                        .filter(|s| !s.trim().is_empty());
                                    candidate_to_mac_import_json(c, existing_rev, existing_acct_id)
                                })
                                .collect();
                            let plan_obj = json!({
                                "plan_id": plan_id,
                                "candidates": mac_cands,
                                "expires_at_ms": now_ms().saturating_add(300_000)
                            });
                            plans.insert(plan_id.clone(), (include_credentials, candidates));
                            if let Some(ref rid) = request_id {
                                json!({ "type": "plan", "request_id": rid, "plan": plan_obj })
                            } else {
                                json!({
                                    "ok": true,
                                    "operation": "plan",
                                    "plan_id": plan_id,
                                    "plan": plan_obj,
                                    "candidates": plan_obj["candidates"]
                                })
                            }
                        }
                        Err(err) => bridge_err(&request_id, err),
                    },
                    None => bridge_err(&request_id, "missing 'path' in plan request"),
                }
            }
            "commit" => handle_bridge_commit(store, suite, req, &request_id, &mut plans, &mut reader),
            "probe_prepare" | "probe" => handle_bridge_probe(
                store, req, &request_id, &mut reader, &mut pending_probe, msg_type == "probe_prepare",
            ).unwrap_or_else(|code| bridge_err(&request_id, code)),
            _ => {
                let src_name = req.str_any(&["source"])
                    .unwrap_or("open_code");
                let candidates: Vec<Value> = req.str_any(&["path"])
                    .and_then(|p| extract_import_candidates_from_path(p, src_name).ok())
                    .map(|found| {
                        found
                            .iter()
                            .map(|c| candidate_to_mac_import_json(c, None, None))
                            .collect()
                    })
                    .unwrap_or_default();
                json!({
                    "ok": true,
                    "type": "discover",
                    "request_id": request_id,
                    "candidates": candidates
                })
            }
        };
        emit_compact_json_line(&reply);
    }
    Ok(0)
}

fn handle_bridge_commit(
    store: &Store,
    suite: &ModulesSuite,
    req: &Value,
    request_id: &Option<String>,
    plans: &mut BTreeMap<String, (bool, Vec<ExtractedImportCandidate>)>,
    reader: &mut BufReader<io::Stdin>,
) -> Value {
    let plan_id = req.str_any(&["plan_id"]).unwrap_or("");
    let Some((may_store_creds, plan_cands)) = plans.remove(plan_id) else {
        return bridge_err(
            request_id,
            format!("unknown or expired import plan '{plan_id}'"),
        );
    };
    let selections = req.arr_any(&["selections"])
        .cloned()
        .unwrap_or_default();
    let mut selection_opts: BTreeMap<String, (Option<String>, bool, bool)> = BTreeMap::new();
    for s in &selections {
        if let Some(cid) = s.str_any(&["candidate_id"]) {
            let disp = s.str_any(&["display_name"])
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(ToString::to_string);
            let upd = s.bool_any(&["update_existing"])
                .unwrap_or(false);
            let enable = s.bool_any(&["enable_models"])
                .unwrap_or(true);
            selection_opts.insert(cid.to_string(), (disp, upd, enable));
        }
    }
    let chosen: Vec<ExtractedImportCandidate> = if selection_opts.is_empty() {
        plan_cands
    } else {
        plan_cands
            .into_iter()
            .filter(|c| selection_opts.contains_key(&c.candidate_id))
            .map(|mut c| {
                if let Some((Some(disp), _, _)) = selection_opts.get(&c.candidate_id) {
                    c.display_name = disp.clone();
                }
                c
            })
            .collect()
    };

    let mut approved_to_commit = Vec::new();
    let mut results = Vec::new();
    for cand in chosen {
        let existing_rec = suite
            .get_record::<Value>("model_connection", &cand.connection_id)
            .ok()
            .flatten();
        let update_ok = selection_opts
            .get(&cand.candidate_id)
            .map(|(_, upd, _)| *upd)
            .unwrap_or(true);
        if existing_rec.is_some() && !update_ok {
            results.push(json!({
                "candidate_id": cand.candidate_id,
                "connection_id": cand.connection_id,
                "status": "skipped",
                "error": "Existing connection requires update confirmation"
            }));
        } else {
            approved_to_commit.push(cand);
        }
    }

    // Perform interactive `credential_request` -> `credential_saved` handshake when framed & secrets included
    let mut saved_accounts: BTreeMap<String, (String, String)> = BTreeMap::new();
    if may_store_creds {
        if let Some(ref rid) = request_id {
            for cand in &approved_to_commit {
                if let Some(ref secret) = cand.secret {
                    let nonce = new_id();
                    let existing_acct = suite
                        .get_record::<Value>("model_connection", &cand.connection_id)
                        .ok()
                        .flatten()
                        .and_then(|r| {
                            r.str_any(&["account_id"])
                                .filter(|s| !s.trim().is_empty())
                                .map(ToString::to_string)
                        });
                    let account_id =
                        existing_acct.unwrap_or_else(|| format!("import-account-{}", new_id()));
                    emit_compact_json_line(&json!({
                        "type": "credential_request",
                        "request_id": rid,
                        "nonce": nonce,
                        "connection_id": cand.connection_id,
                        "endpoint": cand.endpoint,
                        "protocols": [cand.protocol],
                        "account_id": account_id,
                        "secret": secret
                    }));
                    match read_handshake_frame(reader, "credential_saved", &nonce) {
                        Ok(ack) => {
                            if let Some(r) = ack.str_any(&["reference"]) {
                                saved_accounts
                                    .insert(cand.connection_id.clone(), (account_id, r.to_string()));
                            }
                        }
                        Err(err) => return bridge_err(request_id, err),
                    }
                }
            }
        }
    }

    for cand in approved_to_commit {
        let input = import_input(&cand, request_id.is_none() && may_store_creds);
        let account = saved_accounts.get(&cand.connection_id).map(|(id, reference)| json!({
            "id":id, "credential_ref":reference, "display_name":cand.display_name,
            "source":cand.source, "state":"ready"
        }));
        let opts = selection_opts.get(&cand.candidate_id);
        let payload = json!({"input":input,"account":account,"models":cand.models,
            "enable_models":opts.is_none_or(|(_, _, enable)| *enable),
            "update_existing":opts.is_none_or(|(_, update, _)| *update)});
        let error = crate::model_control::connections::save(store, &payload, &Value::Null, true).err().map(|(_, msg)| msg);
        results.push(json!({"candidate_id":cand.candidate_id,"connection_id":cand.connection_id,
            "status":if error.is_some() {"failed"} else {"imported"}, "error":error}));
    }

    if let Some(ref rid) = request_id {
        json!({ "type": "commit", "request_id": rid, "results": results })
    } else {
        json!({
            "ok": true,
            "operation": "commit",
            "plan_id": plan_id,
            "results": results
        })
    }
}

fn handle_bridge_probe(
    store: &Store,
    req: &Value,
    request_id: &Option<String>,
    reader: &mut BufReader<io::Stdin>,
    pending: &mut Option<(String, String)>,
    prepare: bool,
) -> Result<Value, &'static str> {
    use crate::model_control::connections::{build_connection_snapshot, connection_record, configured_connection_record};
    use crate::model_control::probe::Target;

    // Each bridge owns one outstanding confirmation. Consume it even on failure.
    let prior = pending.take();
    let nonce = if prepare {
        new_id()
    } else {
        let (nonce, _) = prior.as_ref().ok_or("missing_probe_confirmation")?;
        if req["request_id"] != nonce.as_str() || req["acknowledge_possible_charges"] != true || req["max_requests"] != 1 {
            return Err("invalid_probe_confirmation");
        }
        nonce.clone()
    };
    let id = req.str_non_empty(&["connection_id"]).ok_or("missing_probe_target")?;
    let cfg = load_active_config(store);
    let record = connection_record(store, &cfg, id).map_err(|_| "storage_error")?.ok_or("invalid_connection")?;
    let snapshot = build_connection_snapshot(&record);
    let target = Target::from_snapshot(req, &snapshot)?;
    let account_revision = match target.account {
        Some(account) => {
            let account = store.get_module_record::<Value>("model_account", account)
                .map_err(|_| "storage_error")?.ok_or("invalid_probe_account")?;
            Some(account["revision"].as_i64().unwrap_or(1))
        }
        None => None,
    };
    if !prepare && (req["account_revision"] != json!(account_revision) || req["account_id"] != json!(target.account)) {
        return Err("invalid_probe_account");
    }
    let mut secret = cfg.llm.connections.iter()
        .find(|c| c.id == id && c.endpoint == target.endpoint)
        .and_then(crate::config::resolve_connection_api_key).unwrap_or_default();
    if secret.is_empty() && target.account.is_some() {
        let challenge = new_id();
        emit_compact_json_line(&json!({
            "type":"credential_read_request", "request_id":request_id, "nonce":challenge,
            "connection_id":id, "endpoint":target.endpoint, "protocol":target.protocol, "account_id":target.account
        }));
        let frame = read_handshake_frame(reader, "credential_read", &challenge).map_err(|_| "missing_credential")?;
        if frame["request_id"] != json!(request_id) { return Err("invalid_probe_confirmation"); }
        secret = frame.str_or(&["secret"], "").to_string();
    }
    if secret.is_empty() && !nola_llm::is_loopback_url(target.endpoint) {
        return Err("missing_credential");
    }
    let proof = sha256_hex(json!([nonce, id, target.revision, target.endpoint, target.model,
        target.protocol, target.account, account_revision, secret]).to_string().as_bytes());
    if prepare {
        let binding = crate::model_control::probe::binding(store, id, target.endpoint, target.protocol, !secret.is_empty());
        *pending = Some((nonce.clone(), proof));
        return Ok(json!({"type":"probe_prepare","request_id":request_id,"confirmation":{
            "request_id":nonce,"connection_id":id,"expected_revision":target.revision,
            "account_id":target.account,"account_revision":account_revision,"credential_binding":binding,
            "model_id":target.model,"protocol":target.protocol,"max_requests":1,"acknowledge_possible_charges":false
        }}));
    }
    if !prior.is_some_and(|(_, expected)| expected == proof) {
        return Err("invalid_probe_confirmation");
    }
    match target.run(store, req, &secret) {
        Ok(updated) => {
            let record = updated.or_else(|| configured_connection_record(store, &cfg, id)).ok_or("invalid_connection")?;
            Ok(json!({"type":"probe","request_id":request_id,"snapshot":build_connection_snapshot(&record)}))
        }
        Err((code, status)) => Ok(json!({"type":"error","request_id":request_id,"error":code,"http_status":status})),
    }
}
