// SPDX-License-Identifier: Apache-2.0
//! CLI and macOS NDJSON bridge adapter for external model configuration import.

use super::*;

pub(crate) use crate::model_import::{
    extract_import_candidates_from_path, extract_import_candidates_with_options,
    upsert_connection_config, ExtractedImportCandidate,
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

pub(super) fn commit_import_candidates(
    store: &Store,
    candidates: &[ExtractedImportCandidate],
    store_secrets: bool,
) -> Result<Vec<String>, String> {
    let mut cfg = load_active_config(store);
    let mut imported_ids = Vec::new();
    let mut imported_sources: BTreeMap<String, String> = BTreeMap::new();
    for cand in candidates {
        let cid = if cand.connection_id.trim().is_empty() {
            new_id()
        } else {
            cand.connection_id.clone()
        };
        let exists = cfg.llm.connections.iter().any(|c| c.id == cid);
        if !exists && cand.endpoint.trim().is_empty() {
            continue;
        }
        let models: Vec<ModelEntry> = cand
            .models
            .iter()
            .map(|s| ModelEntry {
                id: s.clone(),
                context_window: None,
                compact_threshold_tokens: None,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                reasoning_effort: None,
                capabilities: None,
            })
            .collect();
        let api_key = store_secrets.then(|| cand.secret.clone()).flatten();
        upsert_connection_config(
            &mut cfg.llm.connections,
            &cid,
            &cand.endpoint,
            &cand.protocol,
            None,
            api_key,
            None,
            &models,
        );
        if !cand.display_name.is_empty() && cand.display_name != cid {
            cfg.connection_extras.entry(cid.clone()).or_default().name =
                Some(cand.display_name.clone());
        }
        imported_sources.insert(cid.clone(), cand.source.clone());
        imported_ids.push(cid);
    }
    if !imported_ids.is_empty() {
        save_applied_config(store, &cfg)?;
        for cid in &imported_ids {
            let src = imported_sources
                .get(cid)
                .map(String::as_str)
                .unwrap_or("import");
            let _ = upsert_model_connection_module_record(store, &cfg, cid, src);
        }
    }
    Ok(imported_ids)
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
            if frame.get("type").and_then(Value::as_str) == Some(expected_type)
                && frame.get("nonce").and_then(Value::as_str) == Some(expected_nonce)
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
                    .and_then(|v| v.get("candidates").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                let extracted: Vec<ExtractedImportCandidate> = raw_cands
                    .iter()
                    .map(|c| ExtractedImportCandidate {
                        candidate_id: new_id(),
                        connection_id: c
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        display_name: c
                            .get("name")
                            .or_else(|| c.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("imported")
                            .to_string(),
                        source: src_name.clone(),
                        endpoint: c
                            .get("endpoint")
                            .or_else(|| c.get("base_url"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        protocol: c
                            .get("protocol")
                            .and_then(Value::as_str)
                            .unwrap_or("chat_completions")
                            .to_string(),
                        models: c
                            .get("models")
                            .and_then(Value::as_array)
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

        let request_id = frame
            .get("request_id")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let msg_type = frame
            .get("type")
            .or_else(|| frame.get("operation"))
            .or_else(|| frame.get("action"))
            .and_then(Value::as_str)
            .unwrap_or("discover")
            .trim()
            .to_ascii_lowercase();
        let req = frame.get("request").unwrap_or(&frame);

        let reply: Value = match msg_type.as_str() {
            "plan" => {
                let src_name = req
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("open_code")
                    .to_string();
                let include_credentials = req
                    .get("include_credentials")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let allow_environment = req
                    .get("allow_environment")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let credential_path = req
                    .get("credential_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match req.get("path").and_then(Value::as_str) {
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
                                        .and_then(|r| r.get("revision").and_then(Value::as_i64))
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
                                        .and_then(|r| r.get("account_id").and_then(Value::as_str))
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
                            let _ =
                                store.set_kv(&format!("model_import_plan:{plan_id}"), &plan_obj);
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
            "probe_prepare" => handle_bridge_probe_prepare(store, req, &request_id),
            "probe" => handle_bridge_probe(store, suite, req, &request_id, &mut reader),
            _ => {
                let src_name = req
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("open_code");
                let candidates: Vec<Value> = req
                    .get("path")
                    .and_then(Value::as_str)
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
    let plan_id = req.get("plan_id").and_then(Value::as_str).unwrap_or("");
    let Some((may_store_creds, plan_cands)) = plans.remove(plan_id) else {
        return bridge_err(
            request_id,
            format!("unknown or expired import plan '{plan_id}'"),
        );
    };
    let selections = req
        .get("selections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut selection_opts: BTreeMap<String, (Option<String>, bool, bool)> = BTreeMap::new();
    for s in &selections {
        if let Some(cid) = s.get("candidate_id").and_then(Value::as_str) {
            let disp = s
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(ToString::to_string);
            let upd = s
                .get("update_existing")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let enable = s
                .get("enable_models")
                .and_then(Value::as_bool)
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
                            r.get("account_id")
                                .and_then(Value::as_str)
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
                            if let Some(r) = ack.get("reference").and_then(Value::as_str) {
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

    // When framed (macOS Keychain holds secrets), never write raw secrets into SQLite KV config.
    let write_plaintext_secret = request_id.is_none() && may_store_creds;
    if let Err(err) = commit_import_candidates(store, &approved_to_commit, write_plaintext_secret) {
        return bridge_err(request_id, err);
    }

    let ts = now_ms();
    if !saved_accounts.is_empty() {
        let mut cfg = load_active_config(store);
        for (cid, (_, cref)) in &saved_accounts {
            cfg.connection_extras
                .entry(cid.clone())
                .or_default()
                .credential_ref = Some(cref.clone());
        }
        let _ = save_applied_config(store, &cfg);
    }

    for cand in &approved_to_commit {
        let existing_conn = suite
            .get_record::<Value>("model_connection", &cand.connection_id)
            .ok()
            .flatten();
        let mut account_id_for_conn = existing_conn
            .as_ref()
            .and_then(|r| r.get("account_id").and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        if let Some((acct_id, cref)) = saved_accounts.get(&cand.connection_id) {
            let prev_acct_rev = suite
                .get_record::<Value>("model_account", acct_id)
                .ok()
                .flatten()
                .and_then(|v| v.get("revision").and_then(Value::as_i64))
                .unwrap_or(0);
            let acct_rec = json!({
                "id": acct_id,
                "account_id": acct_id,
                "display_name": cand.display_name,
                "source": cand.source,
                "credential_ref": cref,
                "state": "ready",
                "revision": prev_acct_rev + 1,
                "updated_at_ms": ts
            });
            if let Err(e) = suite.upsert_record("model_account", acct_id, &acct_rec) {
                results.push(json!({
                    "candidate_id": cand.candidate_id,
                    "connection_id": cand.connection_id,
                    "status": "failed",
                    "error": e.to_string()
                }));
                continue;
            }
            account_id_for_conn = Some(acct_id.clone());
        }

        let prev_rev = existing_conn
            .as_ref()
            .and_then(|v| v.get("revision").and_then(Value::as_i64))
            .unwrap_or(0);
        let catalog_models: Vec<Value> = cand
            .models
            .iter()
            .filter_map(|mid| {
                crate::daemon::normalize_catalog_model_entry(
                    &Value::String(mid.clone()),
                    &cand.protocol,
                )
            })
            .collect();
        let catalog_val = if !catalog_models.is_empty() {
            json!({
                "observed_at_ms": ts,
                "source": cand.source,
                "models": catalog_models
            })
        } else {
            existing_conn
                .as_ref()
                .and_then(|r| r.get("catalog").cloned())
                .unwrap_or(Value::Null)
        };
        let conn_rec = json!({
            "id": cand.connection_id,
            "connection_id": cand.connection_id,
            "display_name": cand.display_name,
            "base_url": cand.endpoint,
            "protocols": [cand.protocol],
            "account_id": account_id_for_conn,
            "source": cand.source,
            "source_id": cand.connection_id,
            "enabled": true,
            "revision": prev_rev + 1,
            "updated_at_ms": ts,
            "catalog": catalog_val
        });
        if let Err(e) = suite.upsert_record("model_connection", &cand.connection_id, &conn_rec) {
            results.push(json!({
                "candidate_id": cand.candidate_id,
                "connection_id": cand.connection_id,
                "status": "failed",
                "error": e.to_string()
            }));
            continue;
        }

        let enable_models = selection_opts
            .get(&cand.candidate_id)
            .map(|(_, _, en)| *en)
            .unwrap_or(true);
        if enable_models && !cand.models.is_empty() {
            let enable_keys: Vec<String> = cand
                .models
                .iter()
                .map(|mid| format!("{}:{mid}", cand.protocol))
                .collect();
            let _ = crate::daemon::sync_connection_model_profiles(
                store,
                suite,
                &conn_rec,
                &enable_keys,
                None,
                ts,
            );
        }

        results.push(json!({
            "candidate_id": cand.candidate_id,
            "connection_id": cand.connection_id,
            "status": "imported",
            "error": Value::Null
        }));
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

fn handle_bridge_probe_prepare(store: &Store, req: &Value, request_id: &Option<String>) -> Value {
    let conn_id = req.get("connection_id").and_then(Value::as_str).unwrap_or("");
    let expected_rev = req
        .get("expected_revision")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let model_id = req.get("model_id").and_then(Value::as_str).unwrap_or("");
    let proto = req
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("chat_completions");
    let cfg = load_active_config(store);
    let meta = resolve_probe_connection_metadata(store, &cfg, conn_id, req);
    let binding_input = format!(
        "{conn_id}:{expected_rev}:{model_id}:{proto}:{}:{}",
        meta.account_id.as_deref().unwrap_or(""),
        meta.credential_secret
    );
    json!({
        "type": "probe_prepare",
        "request_id": request_id,
        "confirmation": {
            "request_id": new_id(),
            "connection_id": conn_id,
            "expected_revision": expected_rev,
            "account_id": meta.account_id,
            "account_revision": meta.account_revision,
            "credential_binding": sha256_hex(binding_input.as_bytes()),
            "model_id": model_id,
            "protocol": proto,
            "max_requests": 1,
            "acknowledge_possible_charges": false
        }
    })
}

fn handle_bridge_probe(
    store: &Store,
    suite: &ModulesSuite,
    req: &Value,
    request_id: &Option<String>,
    reader: &mut BufReader<io::Stdin>,
) -> Value {
    if !req
        .get("acknowledge_possible_charges")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return bridge_err(
            request_id,
            "probe requires acknowledge_possible_charges: true",
        );
    }
    let conn_id = req.get("connection_id").and_then(Value::as_str).unwrap_or("");
    let expected_rev = req
        .get("expected_revision")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let model_id = req.get("model_id").and_then(Value::as_str).unwrap_or("");
    let proto = req
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("chat_completions");
    let cred_binding = req
        .get("credential_binding")
        .and_then(Value::as_str)
        .unwrap_or("");
    let cfg = load_active_config(store);
    let existing_rec = suite
        .get_record::<Value>("model_connection", conn_id)
        .ok()
        .flatten();
    let meta = resolve_probe_connection_metadata(store, &cfg, conn_id, req);

    let mut api_key = cfg
        .llm
        .connections
        .iter()
        .find(|c| c.id == conn_id)
        .and_then(|c| c.api_key.as_deref())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_default();
    if api_key.is_empty() {
        if let (Some(ref acct_id), Some(ref rid)) = (&meta.account_id, request_id) {
            let nonce = new_id();
            emit_compact_json_line(&json!({
                "type": "credential_read_request",
                "request_id": rid,
                "nonce": nonce,
                "connection_id": conn_id,
                "endpoint": meta.base_url,
                "protocol": proto,
                "account_id": acct_id
            }));
            match read_handshake_frame(reader, "credential_read", &nonce) {
                Ok(cred_frame) => {
                    api_key = cred_frame
                        .get("secret")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                }
                Err(err) => return bridge_err(request_id, err),
            }
        }
    }

    if meta.base_url.trim().is_empty() {
        return bridge_err(request_id, "missing base_url for connection probe");
    }

    match perform_text_generation_probe(conn_id, &meta.base_url, proto, model_id, &api_key) {
        Ok(()) => {
            let ts = now_ms();
            let existing_rev = existing_rec
                .as_ref()
                .and_then(|r| r.get("revision").and_then(Value::as_i64))
                .unwrap_or(0);
            let next_rev = existing_rev.max(expected_rev) + 1;

            let mut rec = existing_rec.unwrap_or_else(|| {
                json!({
                    "id": conn_id,
                    "display_name": meta.display_name,
                    "base_url": meta.base_url,
                    "protocols": [proto],
                    "account_id": meta.account_id,
                    "source": "nola",
                    "source_id": conn_id,
                    "enabled": true
                })
            });
            let mut models_list: Vec<Value> = rec
                .pointer("/catalog/models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let has_model = models_list.iter().any(|m| {
                m.get("model_id").and_then(Value::as_str) == Some(model_id)
                    && m.get("protocol")
                        .and_then(Value::as_str)
                        .unwrap_or(proto)
                        == proto
            });
            if !has_model && !model_id.is_empty() {
                models_list.push(json!({
                    "model_id": model_id,
                    "display_name": model_id,
                    "protocol": proto,
                    "context_window": Value::Null,
                    "output_limit": 16384,
                    "modalities": ["text"],
                    "reasoning_levels": [],
                    "summary_supported": Value::Null,
                    "execution_capabilities": Value::Null
                }));
            }
            let catalog_source = rec
                .pointer("/catalog/source")
                .and_then(Value::as_str)
                .unwrap_or("probe")
                .to_string();
            let catalog_val = json!({
                "observed_at_ms": ts,
                "source": catalog_source,
                "models": models_list
            });

            let mut assessments: Vec<Value> = rec
                .get("capability_assessments")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut existing_override = Value::Null;
            if let Some(pos) = assessments.iter().position(|a| {
                a.get("model_id").and_then(Value::as_str) == Some(model_id)
                    && a.get("protocol").and_then(Value::as_str) == Some(proto)
            }) {
                existing_override = assessments[pos]
                    .get("user_override")
                    .cloned()
                    .unwrap_or(Value::Null);
                assessments.remove(pos);
            }
            assessments.push(json!({
                "model_id": model_id,
                "protocol": proto,
                "evidence": {
                    "text_generation": true,
                    "account_revision": meta.account_revision,
                    "credential_binding": cred_binding,
                    "observed_at_ms": ts
                },
                "user_override": existing_override
            }));

            let existing_protocols: Vec<Value> = rec
                .get("protocols")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty())
                .cloned()
                .unwrap_or_else(|| vec![json!(proto)]);
            let conn_source = rec
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("nola")
                .to_string();
            let conn_source_id = rec
                .get("source_id")
                .cloned()
                .unwrap_or_else(|| json!(conn_id));
            let conn_enabled = rec.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("id".into(), json!(conn_id));
                obj.insert("display_name".into(), json!(meta.display_name));
                obj.insert("base_url".into(), json!(meta.base_url));
                obj.insert("protocols".into(), Value::Array(existing_protocols.clone()));
                obj.insert("account_id".into(), json!(meta.account_id));
                obj.insert("source".into(), json!(conn_source));
                obj.insert("source_id".into(), conn_source_id.clone());
                obj.insert("enabled".into(), json!(conn_enabled));
                obj.insert("revision".into(), json!(next_rev));
                obj.insert("updated_at_ms".into(), json!(ts));
                obj.insert("catalog".into(), catalog_val.clone());
                obj.insert("capability_assessments".into(), json!(assessments));
            }
            let _ = suite.upsert_record("model_connection", conn_id, &rec);

            json!({
                "type": "probe",
                "request_id": request_id,
                "snapshot": {
                    "revision": next_rev,
                    "document": {
                        "format_version": 1,
                        "connection": {
                            "id": conn_id,
                            "display_name": meta.display_name,
                            "base_url": meta.base_url,
                            "protocols": existing_protocols,
                            "account_id": meta.account_id,
                            "source": conn_source,
                            "source_id": conn_source_id,
                            "enabled": conn_enabled
                        },
                        "catalog": catalog_val,
                        "capability_assessments": assessments
                    }
                }
            })
        }
        Err(err) => {
            let status = match err {
                nola_llm::LlmError::Status { status, .. } => Some(status),
                _ => None,
            };
            json!({
                "type": "error",
                "request_id": request_id,
                "error": "text_generation_probe_failed",
                "http_status": status
            })
        }
    }
}
