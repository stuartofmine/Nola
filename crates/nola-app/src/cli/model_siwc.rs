// SPDX-License-Identifier: Apache-2.0
//! Sign in with ChatGPT (SIWC) OAuth bridge, callback listener, and snapshot helpers.

use super::*;

pub(super) type SiwcCallbackResult = Arc<Mutex<Option<Result<String, String>>>>;

#[derive(Clone)]
pub(super) struct SiwcFlowState {
    owner_id: String,
    flow_id: String,
    account_id: String,
    expected_account_revision: Option<i64>,
    display_name: String,
    phase: String,
    authorization_url: Option<String>,
    error: Option<String>,
    account: Option<Value>,
    pkce_verifier: String,
    redirect_uri: String,
    callback_result: SiwcCallbackResult,
    callback_shutdown: Arc<AtomicBool>,
}

impl SiwcFlowState {
    fn sync_callback(&mut self) {
        if self.phase != "awaiting_authorization" {
            return;
        }
        let received = self.callback_result.lock().ok().and_then(|g| g.clone());
        if let Some(res) = received {
            match res {
                Ok(_code) => {
                    self.phase = "authorized".into();
                    self.authorization_url = None;
                    self.error = None;
                }
                Err(code) => {
                    self.phase = "failed".into();
                    self.authorization_url = None;
                    self.error = Some(code);
                }
            }
        }
    }

    fn shutdown_listener(&self) {
        self.callback_shutdown.store(true, Ordering::SeqCst);
    }

    fn to_json(&self) -> Value {
        json!({
            "owner_id": self.owner_id,
            "flow_id": self.flow_id,
            "account_id": self.account_id,
            "expected_account_revision": self.expected_account_revision,
            "phase": self.phase,
            "authorization_url": self.authorization_url,
            "error": self.error,
            "private_session_may_be_retained": false,
            "account": self.account,
            "inference_performed": false
        })
    }
}

pub(super) fn siwc_account_snapshot(
    account_id: &str,
    display_name: &str,
    revision: i64,
    connected: bool,
) -> Value {
    json!({
        "revision": revision,
        "account": {
            "id": account_id,
            "display_name": if display_name.trim().is_empty() { "ChatGPT" } else { display_name },
            "source": "nola_chatgpt",
            "credential_ref": if connected { json!(format!("siwc:{account_id}")) } else { Value::Null },
            "state": if connected { "ready" } else { "disconnected" }
        }
    })
}

pub(super) fn siwc_default_connection_snapshot(account_id: &str, revision: i64) -> Value {
    let conn_id = format!("siwc-{account_id}");
    json!({
        "revision": revision,
        "document": {
            "format_version": 1,
            "connection": {
                "id": conn_id,
                "display_name": "ChatGPT (Sign in with ChatGPT)",
                "base_url": "https://chatgpt.com/backend-api/codex",
                "protocols": ["siwc_responses"],
                "account_id": account_id,
                "source": "nola_chatgpt",
                "source_id": account_id,
                "enabled": true
            },
            "catalog": {
                "observed_at_ms": now_ms(),
                "source": "nola_chatgpt",
                "models": [
                    {
                        "model_id": "gpt-5.3-codex",
                        "display_name": "GPT-5.3 Codex",
                        "protocol": "siwc_responses",
                        "context_window": 272000,
                        "output_limit": 32768,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    },
                    {
                        "model_id": "gpt-5.2-codex",
                        "display_name": "GPT-5.2 Codex",
                        "protocol": "siwc_responses",
                        "context_window": 272000,
                        "output_limit": 32768,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    }
                ]
            },
            "capability_assessments": []
        }
    })
}

pub(super) fn handle_model_siwc_bridge_cmd(
    store: &Store,
    db_path: &Path,
    args: &[String],
) -> Result<u8, String> {
    let vault = Vault::open(default_vault_path(db_path)).map_err(|e| e.to_string())?;
    let cli_op = args
        .first()
        .map(String::as_str)
        .filter(|s| !s.starts_with('-'));

    let run_unframed_op = |op: &str, req: Option<&Value>| -> Result<Value, String> {
        match op {
            "save" | "bind" | "connect" => {
                let account_id = req
                    .and_then(|v| {
                        v.get("account_id")
                            .or_else(|| v.get("id"))
                            .and_then(|s| s.as_str())
                    })
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let email = req
                    .and_then(|v| {
                        v.get("email")
                            .or_else(|| v.get("label"))
                            .or_else(|| v.get("display_name"))
                            .and_then(|s| s.as_str())
                    })
                    .unwrap_or("")
                    .to_string();
                if let Some(tok) = req
                    .and_then(|v| {
                        v.get("access_token")
                            .or_else(|| v.get("token"))
                            .and_then(|s| s.as_str())
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    vault
                        .set_secret("siwc_access_token", tok)
                        .map_err(|e| e.to_string())?;
                    let _ = vault.set_secret(&format!("siwc_access_token:{account_id}"), tok);
                }
                let has_token = vault
                    .get_secret("siwc_access_token")
                    .ok()
                    .flatten()
                    .is_some_and(|s| !s.trim().is_empty());
                let meta = json!({
                    "account_id": account_id,
                    "email": email,
                    "display_name": email,
                    "revision": 1,
                    "session_revision": 1,
                    "authenticated": has_token,
                    "updated_at_ms": now_ms()
                });
                let _ = store.set_kv("siwc_account", &meta);
                let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                Ok(json!({
                    "ok": true,
                    "status": if has_token { "connected" } else { "disconnected" },
                    "authenticated": has_token,
                    "account": meta
                }))
            }
            "forget" | "logout" | "clear" | "disconnect" | "sign_out" => {
                let _ = vault.delete_secret("siwc_access_token");
                if let Some(aid) = req
                    .and_then(|v| v.get("account_id").and_then(|s| s.as_str()))
                    .filter(|s| !s.trim().is_empty())
                {
                    let _ = vault.delete_secret(&format!("siwc_access_token:{aid}"));
                    let _ = store.set_kv(&format!("siwc_account:{aid}"), &Value::Null);
                }
                let _ = store.set_kv("siwc_account", &Value::Null);
                Ok(json!({
                    "ok": true,
                    "status": "disconnected",
                    "authenticated": false,
                    "cleared": true
                }))
            }
            _ => {
                let has_token = vault
                    .get_secret("siwc_access_token")
                    .ok()
                    .flatten()
                    .is_some_and(|s| !s.trim().is_empty());
                let account = store
                    .get_kv("siwc_account")
                    .ok()
                    .flatten()
                    .filter(|v| !v.is_null());
                let accounts: Vec<Value> = account.iter().cloned().collect();
                Ok(json!({
                    "ok": true,
                    "status": if has_token { "connected" } else { "disconnected" },
                    "authenticated": has_token,
                    "account": account,
                    "accounts": accounts
                }))
            }
        }
    };

    if let Some(op) = cli_op {
        let resp = run_unframed_op(&op.to_ascii_lowercase(), None)?;
        emit_compact_json_line(&resp);
        return Ok(0);
    }
    if io::stdin().is_terminal() {
        let resp = run_unframed_op("status", None)?;
        emit_compact_json_line(&resp);
        return Ok(0);
    }

    // Long-lived NDJSON line-by-line loop matching `MacSiwcAccountBridge.swift`
    let owner_id = new_id();
    let mut current_flow: Option<SiwcFlowState> = None;
    let mut reader = BufReader::new(io::stdin());
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("model-siwc-bridge stdin read error: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frame: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                emit_compact_json_line(&json!({
                    "type": "error",
                    "error": "native_siwc_invalid_frame"
                }));
                continue;
            }
        };

        let request_id = frame
            .get("request_id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let raw_type = frame
            .get("type")
            .or_else(|| frame.get("operation"))
            .or_else(|| frame.get("action"))
            .and_then(|v| v.as_str())
            .unwrap_or("status")
            .trim()
            .to_ascii_lowercase();
        let req = frame.get("request").unwrap_or(&frame);

        // Unframed single-line CLI JSON request
        if request_id.is_none()
            && matches!(
                raw_type.as_str(),
                "save"
                    | "bind"
                    | "connect"
                    | "forget"
                    | "logout"
                    | "clear"
                    | "disconnect"
                    | "status"
            )
        {
            match run_unframed_op(&raw_type, Some(req)) {
                Ok(resp) => emit_compact_json_line(&resp),
                Err(e) => emit_compact_json_line(&json!({"ok": false, "error": e})),
            }
            continue;
        }

        // Normalize `update` wrapper (`{"type":"update","request":{"action":"status"|"cancel"|"finish",...}}`)
        let op = if raw_type == "update" {
            req.get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("status")
                .trim()
                .to_ascii_lowercase()
        } else {
            raw_type
        };

        let reply: Value = match op.as_str() {
            "hello" => json!({
                "type": "hello",
                "request_id": request_id,
                "protocol": 1,
                "owner_id": owner_id
            }),
            "start" => {
                if let Some(prev) = current_flow.take() {
                    prev.shutdown_listener();
                }
                let account_id = req
                    .get("account_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let expected_rev = req
                    .get("expected_account_revision")
                    .and_then(|v| v.as_i64());
                let display_name = req
                    .get("display_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ChatGPT")
                    .to_string();
                let pkce = nola_mcp::McpOAuthManager::generate_pkce().ok();
                let state = new_id();
                let (verifier, challenge) = match pkce {
                    Some(p) => (p.verifier, p.challenge),
                    None => {
                        let v = new_id();
                        (v.clone(), v)
                    }
                };
                let (port, callback_result, callback_shutdown) =
                    spawn_siwc_callback_listener(state.clone());
                let redirect_uri = format!("http://localhost:{port}/auth/callback");
                let encoded_redirect: String =
                    url::form_urlencoded::byte_serialize(redirect_uri.as_bytes()).collect();
                let auth_url = format!(
                    "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_EMoamEEZ73f0CkXaXp7hrann&redirect_uri={encoded_redirect}&scope=openid+profile+email+offline_access&code_challenge={challenge}&code_challenge_method=S256&state={state}"
                );
                let flow = SiwcFlowState {
                    owner_id: owner_id.clone(),
                    flow_id: new_id(),
                    account_id,
                    expected_account_revision: expected_rev,
                    display_name,
                    phase: "awaiting_authorization".into(),
                    authorization_url: Some(auth_url),
                    error: None,
                    account: None,
                    pkce_verifier: verifier,
                    redirect_uri,
                    callback_result,
                    callback_shutdown,
                };
                let flow_val = flow.to_json();
                current_flow = Some(flow);
                json!({
                    "type": "flow",
                    "request_id": request_id,
                    "flow": flow_val
                })
            }
            "status" => {
                if let Some(ref mut flow) = current_flow {
                    flow.sync_callback();
                    json!({
                        "type": "flow",
                        "request_id": request_id,
                        "flow": flow.to_json()
                    })
                } else {
                    json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": "native_siwc_private_session_changed"
                    })
                }
            }
            "cancel" => {
                if let Some(ref mut flow) = current_flow {
                    flow.shutdown_listener();
                    flow.phase = "cancelled".into();
                    flow.authorization_url = None;
                    let flow_val = flow.to_json();
                    json!({
                        "type": "flow",
                        "request_id": request_id,
                        "flow": flow_val
                    })
                } else {
                    json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": "native_siwc_private_session_changed"
                    })
                }
            }
            "finish" => {
                if let Some(ref mut flow) = current_flow {
                    flow.sync_callback();
                    flow.shutdown_listener();
                    let next_rev = flow.expected_account_revision.unwrap_or(0) + 1;
                    let acct =
                        siwc_account_snapshot(&flow.account_id, &flow.display_name, next_rev, true);
                    let meta = json!({
                        "account_id": flow.account_id,
                        "display_name": flow.display_name,
                        "revision": next_rev,
                        "session_revision": 1,
                        "authenticated": true,
                        "redirect_uri": flow.redirect_uri,
                        "has_pkce_verifier": !flow.pkce_verifier.is_empty(),
                        "updated_at_ms": now_ms()
                    });
                    let _ = store.set_kv("siwc_account", &meta);
                    let _ = store.set_kv(&format!("siwc_account:{}", flow.account_id), &meta);
                    upsert_siwc_model_account_record(
                        store,
                        &flow.account_id,
                        &flow.display_name,
                        next_rev,
                        true,
                    );
                    flow.phase = "committed".into();
                    flow.authorization_url = None;
                    flow.account = Some(acct);
                    let flow_val = flow.to_json();
                    json!({
                        "type": "flow",
                        "request_id": request_id,
                        "flow": flow_val
                    })
                } else {
                    json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": "native_siwc_private_session_changed"
                    })
                }
            }
            "account_status" | "models" | "discovermodels" | "refresh" | "sign_out"
            | "disconnect" => {
                let account_id = req
                    .get("account_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("siwc-default")
                    .to_string();
                let expected_rev = req
                    .get("expected_account_revision")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1);
                let stored_meta = store
                    .get_kv(&format!("siwc_account:{account_id}"))
                    .ok()
                    .flatten()
                    .filter(|v| !v.is_null())
                    .or_else(|| {
                        store
                            .get_kv("siwc_account")
                            .ok()
                            .flatten()
                            .filter(|v| !v.is_null())
                    });
                let stored_rev = stored_meta
                    .as_ref()
                    .and_then(|m| m.get("revision").and_then(|v| v.as_i64()))
                    .unwrap_or(expected_rev)
                    .max(expected_rev);
                let mut session_rev = stored_meta
                    .as_ref()
                    .and_then(|m| m.get("session_revision").and_then(|v| v.as_i64()))
                    .unwrap_or(1);
                let display_name = stored_meta
                    .as_ref()
                    .and_then(|m| {
                        m.get("display_name")
                            .or_else(|| m.get("email"))
                            .and_then(|v| v.as_str())
                    })
                    .unwrap_or("ChatGPT")
                    .to_string();
                let has_token = vault
                    .get_secret(&format!("siwc_access_token:{account_id}"))
                    .ok()
                    .flatten()
                    .is_some_and(|s| !s.trim().is_empty())
                    || vault
                        .get_secret("siwc_access_token")
                        .ok()
                        .flatten()
                        .is_some_and(|s| !s.trim().is_empty())
                    || stored_meta
                        .as_ref()
                        .and_then(|m| m.get("authenticated").and_then(|v| v.as_bool()))
                        .unwrap_or(false);

                match op.as_str() {
                    "sign_out" | "disconnect" => {
                        let _ = vault.delete_secret("siwc_access_token");
                        let _ = vault.delete_secret(&format!("siwc_access_token:{account_id}"));
                        let next_rev = stored_rev + 1;
                        let meta = json!({
                            "account_id": account_id,
                            "display_name": display_name,
                            "revision": next_rev,
                            "session_revision": session_rev + 1,
                            "authenticated": false,
                            "updated_at_ms": now_ms()
                        });
                        let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                        let _ = store.set_kv("siwc_account", &Value::Null);
                        upsert_siwc_model_account_record(
                            store,
                            &account_id,
                            &display_name,
                            next_rev,
                            false,
                        );
                        let conn_id = format!("siwc-{account_id}");
                        if let Ok(Some(mut existing_conn)) =
                            store.get_module_record::<Value>("model_connection", &conn_id)
                        {
                            let c_rev = existing_conn
                                .get("revision")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(1)
                                + 1;
                            if let Some(obj) = existing_conn.as_object_mut() {
                                obj.insert("enabled".into(), json!(false));
                                obj.insert("revision".into(), json!(c_rev));
                                obj.insert("updated_at_ms".into(), json!(now_ms()));
                            }
                            let _ = store.put_module_record(
                                "model_connection",
                                &conn_id,
                                &existing_conn,
                            );
                        }
                        json!({
                            "type": "account",
                            "request_id": request_id,
                            "result": {
                                "owner_id": owner_id,
                                "account_id": account_id,
                                "account": siwc_account_snapshot(&account_id, &display_name, next_rev, false),
                                "session": {
                                    "account_id": account_id,
                                    "session_revision": session_rev + 1,
                                    "signed_in": false,
                                    "plan_usage_authorized": false,
                                    "reauthorization_required": false,
                                    "revocation_unconfirmed": false
                                },
                                "connection": Value::Null,
                                "inference_performed": false
                            }
                        })
                    }
                    "refresh" => {
                        session_rev += 1;
                        let meta = json!({
                            "account_id": account_id,
                            "display_name": display_name,
                            "revision": stored_rev,
                            "session_revision": session_rev,
                            "authenticated": has_token,
                            "updated_at_ms": now_ms()
                        });
                        let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                        json!({
                            "type": "account",
                            "request_id": request_id,
                            "result": {
                                "owner_id": owner_id,
                                "account_id": account_id,
                                "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, has_token),
                                "session": {
                                    "account_id": account_id,
                                    "session_revision": session_rev,
                                    "signed_in": has_token,
                                    "plan_usage_authorized": has_token,
                                    "reauthorization_required": !has_token,
                                    "revocation_unconfirmed": false
                                },
                                "connection": Value::Null,
                                "inference_performed": false
                            }
                        })
                    }
                    "models" | "discovermodels" => {
                        let conn_snap = siwc_default_connection_snapshot(&account_id, stored_rev);
                        let _ = store.set_kv(&format!("siwc_connection:{account_id}"), &conn_snap);
                        upsert_siwc_model_account_record(
                            store,
                            &account_id,
                            &display_name,
                            stored_rev,
                            has_token,
                        );
                        upsert_siwc_model_connection_record(store, &conn_snap);
                        json!({
                            "type": "account",
                            "request_id": request_id,
                            "result": {
                                "owner_id": owner_id,
                                "account_id": account_id,
                                "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, has_token),
                                "session": {
                                    "account_id": account_id,
                                    "session_revision": session_rev,
                                    "signed_in": has_token,
                                    "plan_usage_authorized": has_token,
                                    "reauthorization_required": !has_token,
                                    "revocation_unconfirmed": false
                                },
                                "connection": conn_snap,
                                "inference_performed": false
                            }
                        })
                    }
                    _ => {
                        // account_status
                        json!({
                            "type": "account",
                            "request_id": request_id,
                            "result": {
                                "owner_id": owner_id,
                                "account_id": account_id,
                                "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, has_token),
                                "session": {
                                    "account_id": account_id,
                                    "session_revision": session_rev,
                                    "signed_in": has_token,
                                    "plan_usage_authorized": has_token,
                                    "reauthorization_required": !has_token,
                                    "revocation_unconfirmed": false
                                },
                                "connection": Value::Null,
                                "inference_performed": false
                            }
                        })
                    }
                }
            }
            _ => json!({
                "type": "error",
                "request_id": request_id,
                "error": format!("unsupported_siwc_action:{op}")
            }),
        };
        emit_compact_json_line(&reply);
    }
    Ok(0)
}

pub(super) fn spawn_siwc_callback_listener(
    expected_state: String,
) -> (u16, SiwcCallbackResult, Arc<AtomicBool>) {
    let result = Arc::new(Mutex::new(None));
    let shutdown = Arc::new(AtomicBool::new(false));
    let listener = std::net::TcpListener::bind("127.0.0.1:1455")
        .or_else(|_| std::net::TcpListener::bind("127.0.0.1:0"));
    let Ok(listener) = listener else {
        return (1455, result, shutdown);
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(1455);
    let _ = listener.set_nonblocking(true);
    let res_clone = Arc::clone(&result);
    let stop_clone = Arc::clone(&shutdown);
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !stop_clone.load(Ordering::SeqCst) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = [0u8; 4096];
                    if let Ok(n) = stream.read(&mut buf) {
                        let req_str = String::from_utf8_lossy(&buf[..n]);
                        let first_line = req_str.lines().next().unwrap_or("");
                        let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                        if path.starts_with("/auth/callback") {
                            let parsed_url =
                                url::Url::parse(&format!("http://localhost{path}")).ok();
                            let mut code: Option<String> = None;
                            let mut state: Option<String> = None;
                            let mut err: Option<String> = None;
                            if let Some(u) = parsed_url {
                                for (k, v) in u.query_pairs() {
                                    match k.as_ref() {
                                        "code" => code = Some(v.into_owned()),
                                        "state" => state = Some(v.into_owned()),
                                        "error" => err = Some(v.into_owned()),
                                        _ => {}
                                    }
                                }
                            }
                            let (status_line, body, outcome) = if let Some(e) = err {
                                let mapped = if e == "access_denied" {
                                    "native_siwc_authorization_declined".to_string()
                                } else {
                                    format!("native_siwc_authorization_declined:{e}")
                                };
                                (
                                    "HTTP/1.1 200 OK",
                                    "<html><body><h3>Authorization declined. You may close this tab.</h3></body></html>",
                                    Err(mapped),
                                )
                            } else if state.as_deref() != Some(expected_state.as_str()) {
                                (
                                    "HTTP/1.1 400 Bad Request",
                                    "<html><body><h3>Invalid OAuth state.</h3></body></html>",
                                    Err("native_siwc_authorization_expired".to_string()),
                                )
                            } else if let Some(c) = code.filter(|s| !s.trim().is_empty()) {
                                (
                                    "HTTP/1.1 200 OK",
                                    "<html><body><h3>Sign-in complete! You may close this tab and return to Nola.</h3></body></html>",
                                    Ok(c),
                                )
                            } else {
                                (
                                    "HTTP/1.1 400 Bad Request",
                                    "<html><body><h3>Missing authorization code.</h3></body></html>",
                                    Err("native_siwc_authorization_expired".to_string()),
                                )
                            };
                            let resp = format!(
                                "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                            if let Ok(mut g) = res_clone.lock() {
                                *g = Some(outcome);
                            }
                            break;
                        } else {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
    });
    (port, result, shutdown)
}

pub(super) fn upsert_siwc_model_account_record(
    store: &Store,
    account_id: &str,
    display_name: &str,
    revision: i64,
    connected: bool,
) {
    let rec = json!({
        "id": account_id,
        "account_id": account_id,
        "display_name": if display_name.trim().is_empty() { "ChatGPT" } else { display_name },
        "source": "nola_chatgpt",
        "credential_ref": if connected { json!(format!("siwc:{account_id}")) } else { Value::Null },
        "state": if connected { "ready" } else { "disconnected" },
        "revision": revision,
        "updated_at_ms": now_ms()
    });
    let _ = store.put_module_record("model_account", account_id, &rec);
}

pub(super) fn upsert_siwc_model_connection_record(store: &Store, conn_snap: &Value) {
    let Some(conn) = conn_snap.pointer("/document/connection") else {
        return;
    };
    let Some(conn_id) = conn.get("id").and_then(|v| v.as_str()) else {
        return;
    };
    let rev = conn_snap
        .get("revision")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let mut rec = conn.clone();
    if let Some(obj) = rec.as_object_mut() {
        obj.insert("revision".into(), json!(rev));
        obj.insert("updated_at_ms".into(), json!(now_ms()));
        if let Some(cat) = conn_snap.pointer("/document/catalog") {
            obj.insert("catalog".into(), cat.clone());
        }
        if let Some(ass) = conn_snap.pointer("/document/capability_assessments") {
            obj.insert("capability_assessments".into(), ass.clone());
        }
    }
    let _ = store.put_module_record("model_connection", conn_id, &rec);
}
