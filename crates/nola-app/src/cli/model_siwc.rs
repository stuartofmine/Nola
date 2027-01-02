// SPDX-License-Identifier: AGPL-3.0-only
//! Sign in with ChatGPT (SIWC) OAuth bridge, callback listener, and snapshot helpers.

use crate::json_args::JsonValueExt;
use crate::model_control::chatgpt_sign_in::{self as sign_in, SignIn, Signed};
use super::*;

/// What came back from the browser: the tokens of the new session, or the code of the error.
pub(super) type SiwcCallbackResult = Arc<Mutex<Option<Result<Signed, String>>>>;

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
    callback_result: SiwcCallbackResult,
    callback_shutdown: Arc<AtomicBool>,
}

impl SiwcFlowState {
    fn sync_callback(&mut self) {
        if self.phase != "awaiting_authorization" { return; }
        let error = match self.callback_result.lock().ok().as_deref() {
            Some(Some(Ok(_))) => None,
            Some(Some(Err(code))) => Some(code.clone()),
            _ => return,
        };
        self.authorization_url = None;
        self.phase = if error.is_none() { "authorized" } else { "failed" }.into();
        self.error = error;
    }

    fn shutdown_listener(&self) { self.callback_shutdown.store(true, Ordering::SeqCst); }

    fn to_json(&self) -> Value {
        json!({
            "owner_id": self.owner_id, "flow_id": self.flow_id, "account_id": self.account_id,
            "expected_account_revision": self.expected_account_revision, "phase": self.phase,
            "authorization_url": self.authorization_url, "error": self.error,
            "private_session_may_be_retained": false, "account": self.account, "inference_performed": false
        })
    }
}

pub(super) fn siwc_account_snapshot(account_id: &str, display_name: &str, revision: i64, connected: bool) -> Value {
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

/// The client that a saved session belongs to; empty for a session of Nola 0.1.9 and before.
pub(crate) fn client_of(vault: &Vault, account_id: &str) -> String {
    vault.get_secret(&format!("siwc_client_id:{account_id}")).ok().flatten().unwrap_or_default()
}

/// The code that the Mac app has words for.
fn native_error(code: &str) -> String {
    format!("native_siwc_{}", match code {
        "authorization_declined" => "authorization_declined",
        "plan_consent_required" => "plan_consent_required",
        "account_mismatch" => "account_changed",
        "provider_request_failed" | "invalid_provider_response" | "authorization_unavailable" => "authorization_network",
        _ => "authorization_expired",
    })
}

fn store_siwc_oauth_tokens(vault: &Vault, account_id: Option<&str>, conn_secret_key: Option<&str>, tok_json: &Value) -> Option<String> {
    let access = tok_json.str_any(&["access_token"]).map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
    if let Some(ref a) = access {
        let _ = vault.set_secret("siwc_access_token", a);
        if let Some(aid) = account_id { let _ = vault.set_secret(&format!("siwc_access_token:{aid}"), a); }
        if let Some(ck) = conn_secret_key { let _ = vault.set_secret(ck, a); }
    }
    if let Some(rt) = tok_json.str_any(&["refresh_token"]).map(str::trim).filter(|s| !s.is_empty()) {
        let _ = vault.set_secret("siwc_refresh_token", rt);
        if let Some(aid) = account_id { let _ = vault.set_secret(&format!("siwc_refresh_token:{aid}"), rt); }
    }
    access
}

fn jwt_is_expired_or_expiring(token: &str, leeway_secs: i64) -> bool {
    crate::model_control::chatgpt_plan::access_expiry_hint(token)
        .is_some_and(|exp| exp <= (nola_types::now_ms() / 1000).saturating_add(leeway_secs))
}

/// A token that is still valid, and the address that belongs to it.
pub(crate) fn renew_route(store: &Store, route: &mut nola_types::ModelRouteConfig) {
    if crate::model_control::chatgpt_plan::is_plan_reference(&route.connection_id) {
        if let Some(fresh) = crate::model_control::chatgpt_plan::fresh_access(store, &route.connection_id) {
            route.api_key = fresh;
            return;
        }
    }
    if let Some(fresh) = ensure_fresh_siwc_access_token(store, &route.connection_id, &route.api_key) { route.api_key = fresh; }
    // A saved choice can still name the address of an earlier session.
    if let Some(account_id) = route.connection_id.strip_prefix("siwc-") {
        if let Ok(vault) = crate::config::open_vault_for_store(store) { route.endpoint = sign_in::endpoint(&client_of(&vault, account_id)); }
    }
}

fn ensure_fresh_siwc_access_token(store: &Store, connection_id: &str, current_token: &str) -> Option<String> {
    const EXPIRY_LEEWAY_SECS: i64 = 60;
    let trimmed = current_token.trim();
    if !trimmed.is_empty() && !jwt_is_expired_or_expiring(trimmed, EXPIRY_LEEWAY_SECS) { return None; }

    static SIWC_REFRESH_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    let _guard = SIWC_REFRESH_LOCK.get_or_init(|| Mutex::new(())).lock().ok();
    let vault = crate::config::open_vault_for_store(store).ok()?;
    let conn_id = connection_id.trim();
    let account_id = conn_id.strip_prefix("siwc-").map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
        .or_else(|| store.get_kv("siwc_account").ok().flatten().and_then(|v| v.str_non_empty(&["account_id", "id"]).map(ToString::to_string)));
    let conn_secret_key = (!conn_id.is_empty()).then(|| crate::config::vault_secret_key(conn_id));

    let mut keys = Vec::with_capacity(3);
    if let Some(ref aid) = account_id { keys.push(format!("siwc_access_token:{aid}")); }
    keys.push("siwc_access_token".into());
    if let Some(ref ck) = conn_secret_key { keys.push(ck.clone()); }
    for key in &keys {
        if let Ok(Some(cand)) = vault.get_secret(key) {
            let ct = cand.trim();
            if !ct.is_empty() && !jwt_is_expired_or_expiring(ct, EXPIRY_LEEWAY_SECS) {
                if let Some(ref ck) = conn_secret_key { if key != ck { let _ = vault.set_secret(ck, ct); } }
                return Some(ct.to_string());
            }
        }
    }

    let refresh_token = account_id.as_deref()
        .and_then(|aid| vault.get_secret(&format!("siwc_refresh_token:{aid}")).ok().flatten())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| vault.get_secret("siwc_refresh_token").ok().flatten().filter(|s| !s.trim().is_empty()))?;
    let client = account_id.as_deref().map(|aid| client_of(&vault, aid)).unwrap_or_default();
    let tok_json = sign_in::renew(&client, refresh_token.trim()).ok()?;
    store_siwc_oauth_tokens(&vault, account_id.as_deref(), conn_secret_key.as_deref(), &tok_json)
}

/// The models of the plan with what each one can do.
pub(crate) fn fetch_siwc_live_models(client: &str, access_token: &str) -> Option<Vec<Value>> {
    let list = sign_in::models(client, access_token)?;
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    for item in &list {
        let Some(model_id) = item.str_non_empty(&["slug", "id", "model_id"]) else { continue };
        if !seen.insert(model_id.to_string()) { continue; }
        let display_name = item.str_non_empty(&["display_name", "title", "name"]).unwrap_or(model_id);
        let context_window = item.u64_any(&["context_window", "context_length"]).unwrap_or(272_000);
        let output_limit = item.u64_any(&["max_output_tokens", "output_limit"]).unwrap_or(32_768);
        let modalities: Vec<Value> = item.arr_any(&["input_modalities", "modalities"])
            .map(|a| a.iter().filter_map(Value::as_str).map(|s| json!(s)).collect())
            .filter(|v: &Vec<Value>| !v.is_empty()).unwrap_or_else(|| vec![json!("text"), json!("image")]);
        let reasoning_levels: Vec<Value> = match item.arr_any(&["supported_reasoning_levels", "reasoning_levels"]) {
            Some(arr) => arr.iter().filter_map(|v| v.as_str().or_else(|| v.str_any(&["effort"])).map(|s| json!(s))).collect(),
            None if item.bool_any(&["reasoning", "thinking"]) == Some(false) => Vec::new(),
            None => vec![json!("low"), json!("medium"), json!("high")],
        };
        let reasoning_supported = !reasoning_levels.is_empty();
        out.push(json!({
            "model_id": model_id, "display_name": display_name, "protocol": "siwc_responses",
            "context_window": context_window, "output_limit": output_limit, "modalities": modalities,
            "reasoning_levels": reasoning_levels, "summary_supported": reasoning_supported,
            "execution_capabilities": {
                "toolCalls": true,
                "imageInput": modalities.iter().any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("image"))),
                "reasoning": reasoning_supported, "samplingParameters": false
            }
        }));
    }
    (!out.is_empty()).then_some(out)
}

fn sync_siwc_into_applied_config(store: &Store, account_id: &str, conn_snap: &Value, token: Option<&str>) {
    let conn_id = format!("siwc-{account_id}");
    let models_arr = conn_snap.pointer("/document/catalog/models").and_then(Value::as_array).cloned().unwrap_or_default();
    if models_arr.is_empty() { return; }
    let mut cfg = load_active_config(store);
    let entries: Vec<ModelEntry> = models_arr.iter().filter_map(|m| {
        let id = m.str_non_empty(&["model_id"])?;
        let reasoning_levels: Vec<String> = m.arr_any(&["reasoning_levels"]).into_iter().flatten()
            .filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string).collect();
        let reasoning = m.pointer("/execution_capabilities/reasoning").and_then(Value::as_bool).unwrap_or(!reasoning_levels.is_empty());
        let image_input = m.pointer("/execution_capabilities/imageInput").and_then(Value::as_bool)
            .unwrap_or_else(|| m.arr_any(&["modalities"]).map_or(true, |a| a.iter().filter_map(Value::as_str).any(|s| s.eq_ignore_ascii_case("image"))));
        Some(ModelEntry {
            id: id.to_string(),
            context_window: m.u64_any(&["context_window"]).map(|v| v as usize),
            max_output_tokens: m.u64_any(&["output_limit"]).map(|v| v as usize),
            capabilities: Some(nola_types::ModelCapabilities {
                image_input, reasoning, stream_reasoning: reasoning, supported_reasoning_levels: reasoning_levels,
                supports_reasoning_summary: m.bool_any(&["summary_supported"]).unwrap_or(reasoning),
                ..Default::default()
            }),
            ..Default::default()
        })
    }).collect();
    let Some(first_model) = entries.first().map(|e| e.id.clone()) else { return };
    let new_conn = ConnectionConfig {
        id: conn_id.clone(), endpoint: conn_snap.pointer("/document/connection/base_url").and_then(Value::as_str).unwrap_or_default().into(),
        protocol: Some("siwc_responses".into()), provider: Some("openai".into()),
        api_key: token.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string),
        api_key_env: None, headers: Default::default(), models: entries,
    };
    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) { *existing = new_conn; }
    else { cfg.llm.connections.push(new_conn); }
    if cfg.llm.default_model.is_none() {
        cfg.llm.default_model = Some(DefaultModelSelection { connection: conn_id, model: first_model });
    }
    let _ = save_applied_config(store, &cfg);
}

pub(crate) fn siwc_default_connection_snapshot(account_id: &str, client: &str, revision: i64) -> Value {
    let models: Vec<Value> = [
        ("gpt-6.2-sol", "GPT-6.2 Sol", 1_050_000u64, &["low", "medium", "high", "xhigh"][..]),
        ("gpt-6.2-astra", "GPT-6.2 Astra", 1_050_000, &["low", "medium", "high", "xhigh"]),
        ("gpt-6.1-sol", "GPT-6.1 Sol", 1_050_000, &["low", "medium", "high", "xhigh"]),
        ("gpt-6.1-terra", "GPT-6.1 Terra", 1_050_000, &["low", "medium", "high"]),
        ("gpt-6-luna", "GPT-6 Luna", 400_000, &["low", "medium", "high"]),
    ].into_iter().map(|(id, name, ctx, levels)| json!({
        "model_id": id, "display_name": name, "protocol": "siwc_responses",
        "context_window": ctx, "output_limit": 128_000, "modalities": ["text", "image"],
        "reasoning_levels": levels, "summary_supported": true, "execution_capabilities": Value::Null
    })).collect();
    json!({
        "revision": revision,
        "document": {
            "format_version": 1,
            "connection": {
                "id": format!("siwc-{account_id}"), "display_name": "ChatGPT",
                "base_url": sign_in::endpoint(client), "protocols": ["siwc_responses"],
                "account_id": account_id, "source": "nola_chatgpt", "source_id": account_id, "enabled": true
            },
            "catalog": { "observed_at_ms": now_ms(), "source": "nola_chatgpt", "models": models },
            "capability_assessments": []
        }
    })
}

pub(crate) fn bridged_chatgpt_plan_connection_snapshot(
    plan: &crate::model_control::chatgpt_plan::BridgedPlanAccountSummary, revision: i64,
) -> Value {
    let models: Vec<Value> = if plan.models.is_empty() {
        siwc_default_connection_snapshot(&plan.account_id, "", revision)
            .pointer("/document/catalog/models").and_then(Value::as_array).cloned().unwrap_or_default()
    } else {
        plan.models.iter().map(|(slug, display_name)| json!({
            "model_id": slug, "display_name": display_name, "protocol": "siwc_responses",
            "context_window": crate::model_catalog::resolve_model_context_window(None, &plan.endpoint, slug, false),
            "output_limit": 32_768, "modalities": ["text", "image"],
            "reasoning_levels": ["low", "medium", "high"], "summary_supported": true, "execution_capabilities": Value::Null
        })).collect()
    };
    json!({
        "revision": revision,
        "document": {
            "format_version": 1,
            "connection": {
                "id": plan.account_id, "display_name": "ChatGPT",
                "base_url": plan.endpoint, "protocols": ["siwc_responses"],
                "account_id": plan.account_id, "source": "chatgpt_plan", "source_id": plan.account_id, "enabled": true
            },
            "catalog": { "observed_at_ms": now_ms(), "source": "chatgpt_plan", "models": models },
            "capability_assessments": []
        }
    })
}

pub(crate) fn query_siwc_status(store: &Store, vault: &Vault) -> Value {
    let has_token = vault.get_secret("siwc_access_token").ok().flatten().is_some_and(|s| !s.trim().is_empty());
    let account = store.get_kv("siwc_account").ok().flatten().filter(|v| !v.is_null());
    if !has_token && account.is_none() {
        if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
            let bridged = json!({
                "account_id": plan.account_id, "email": plan.label, "display_name": plan.label,
                "source": "chatgpt_plan", "revision": 1, "session_revision": 1, "authenticated": true
            });
            return json!({ "ok": true, "status": "connected", "authenticated": true, "account": bridged.clone(), "accounts": [bridged] });
        }
    }
    let accounts: Vec<Value> = account.iter().cloned().collect();
    json!({ "ok": true, "status": if has_token { "connected" } else { "disconnected" }, "authenticated": has_token, "account": account, "accounts": accounts })
}

#[allow(clippy::too_many_arguments)]
fn siwc_account_reply(
    request_id: &Option<String>, owner_id: &str, account_id: &str, display_name: &str,
    rev: i64, session_rev: i64, signed_in: bool, reauth_required: bool, connection: Value,
) -> Value {
    json!({
        "type": "account", "request_id": request_id,
        "result": {
            "owner_id": owner_id, "account_id": account_id,
            "account": siwc_account_snapshot(account_id, display_name, rev, signed_in),
            "session": {
                "account_id": account_id, "session_revision": session_rev, "signed_in": signed_in,
                "plan_usage_authorized": signed_in, "reauthorization_required": reauth_required,
                "revocation_unconfirmed": false
            },
            "connection": connection, "inference_performed": false
        }
    })
}

fn attach_live_models(conn_snap: &mut Value, client: &str, token: &str) {
    if let Some(live_models) = fetch_siwc_live_models(client, token) {
        if let Some(cat) = conn_snap.pointer_mut("/document/catalog").and_then(Value::as_object_mut) {
            cat.insert("models".into(), Value::Array(live_models));
            cat.insert("source".into(), json!("nola_chatgpt_live"));
        }
    }
}

pub(super) fn handle_model_siwc_bridge_cmd(store: &Store, db_path: &Path, args: &[String]) -> Result<u8, String> {
    let vault = Vault::open(default_vault_path(db_path)).map_err(|e| e.to_string())?;
    let cli_op = args.first().map(String::as_str).filter(|s| !s.starts_with('-'));

    let run_unframed_op = |op: &str, req: Option<&Value>| -> Result<Value, String> {
        match op {
            "save" | "bind" | "connect" => {
                let account_id = req.and_then(|v| v.str_non_empty(&["account_id", "id"])).map(ToString::to_string).unwrap_or_else(new_id);
                let email = req.and_then(|v| v.str_any(&["email", "label", "display_name"])).unwrap_or("").to_string();
                if let Some(tok) = req.and_then(|v| v.str_non_empty(&["access_token", "token"])) {
                    vault.set_secret("siwc_access_token", tok).map_err(|e| e.to_string())?;
                    let _ = vault.set_secret(&format!("siwc_access_token:{account_id}"), tok);
                }
                let has_token = vault.get_secret("siwc_access_token").ok().flatten().is_some_and(|s| !s.trim().is_empty());
                let meta = json!({
                    "account_id": account_id, "email": email, "display_name": email,
                    "revision": 1, "session_revision": 1, "authenticated": has_token, "updated_at_ms": now_ms()
                });
                let _ = store.set_kv("siwc_account", &meta);
                let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                Ok(json!({ "ok": true, "status": if has_token { "connected" } else { "disconnected" }, "authenticated": has_token, "account": meta }))
            }
            "forget" | "logout" | "clear" | "disconnect" | "sign_out" => {
                let _ = vault.delete_secret("siwc_access_token");
                if let Some(aid) = req.and_then(|v| v.str_non_empty(&["account_id"])) {
                    let _ = vault.delete_secret(&format!("siwc_access_token:{aid}"));
                    let _ = store.set_kv(&format!("siwc_account:{aid}"), &Value::Null);
                }
                let _ = store.set_kv("siwc_account", &Value::Null);
                Ok(json!({ "ok": true, "status": "disconnected", "authenticated": false, "cleared": true }))
            }
            _ => Ok(query_siwc_status(store, &vault)),
        }
    };

    if let Some(op) = cli_op { emit_compact_json_line(&run_unframed_op(&op.to_ascii_lowercase(), None)?); return Ok(0); }
    if io::stdin().is_terminal() { emit_compact_json_line(&run_unframed_op("status", None)?); return Ok(0); }

    let owner_id = new_id();
    let mut current_flow: Option<SiwcFlowState> = None;
    let (mut reader, mut line) = (BufReader::new(io::stdin()), String::new());
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| format!("model-siwc-bridge stdin read error: {e}"))? == 0 { break; }
        let trimmed = line.trim();
        if trimmed.is_empty() { continue; }
        let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
            emit_compact_json_line(&json!({ "type": "error", "error": "native_siwc_invalid_frame" }));
            continue;
        };

        let request_id = frame.str_any(&["request_id"]).map(ToString::to_string);
        let raw_type = frame.str_or(&["type", "operation", "action"], "status").trim().to_ascii_lowercase();
        let req = frame.get("request").unwrap_or(&frame);

        if request_id.is_none() && matches!(raw_type.as_str(), "save" | "bind" | "connect" | "forget" | "logout" | "clear" | "disconnect" | "status") {
            match run_unframed_op(&raw_type, Some(req)) {
                Ok(resp) => emit_compact_json_line(&resp),
                Err(e) => emit_compact_json_line(&json!({"ok": false, "error": e})),
            }
            continue;
        }

        let op = if raw_type == "update" { req.str_or(&["action"], "status").trim().to_ascii_lowercase() } else { raw_type };
        let reply: Value = match op.as_str() {
            "hello" => json!({ "type": "hello", "request_id": request_id, "protocol": 1, "owner_id": owner_id }),
            "start" => {
                if let Some(prev) = current_flow.take() { prev.shutdown_listener(); }
                let account_id = req.str_non_empty(&["account_id"]).map(ToString::to_string).unwrap_or_else(new_id);
                let expected_rev = req.i64_any(&["expected_account_revision"]);
                let display_name = req.str_or(&["display_name"], "ChatGPT").to_string();
                let (client, subject) = (client_of(&vault, &account_id), vault.get_secret(&format!("siwc_subject:{account_id}")).ok().flatten().unwrap_or_default());
                let (authorization_url, callback_result, callback_shutdown) = match spawn_siwc_callback_listener(store, &client, &subject) {
                    Ok(bound) => bound,
                    Err(err) => {
                        emit_compact_json_line(&json!({ "type": "error", "request_id": request_id, "error": err }));
                        continue;
                    }
                };
                let flow = SiwcFlowState {
                    owner_id: owner_id.clone(), flow_id: new_id(), account_id, expected_account_revision: expected_rev,
                    display_name, phase: "awaiting_authorization".into(), authorization_url: Some(authorization_url),
                    error: None, account: None, callback_result, callback_shutdown,
                };
                let flow_val = flow.to_json();
                current_flow = Some(flow);
                json!({ "type": "flow", "request_id": request_id, "flow": flow_val })
            }
            "status" => match current_flow.as_mut() {
                Some(flow) => { flow.sync_callback(); json!({ "type": "flow", "request_id": request_id, "flow": flow.to_json() }) }
                None => json!({ "type": "error", "request_id": request_id, "error": "native_siwc_private_session_changed" }),
            },
            "cancel" => match current_flow.as_mut() {
                Some(flow) => {
                    flow.shutdown_listener();
                    flow.phase = "cancelled".into();
                    flow.authorization_url = None;
                    json!({ "type": "flow", "request_id": request_id, "flow": flow.to_json() })
                }
                None => json!({ "type": "error", "request_id": request_id, "error": "native_siwc_private_session_changed" }),
            },
            "finish" => match current_flow.as_mut() {
                Some(flow) => {
                    flow.sync_callback();
                    flow.shutdown_listener();
                    let signed = flow.callback_result.lock().ok().and_then(|mut slot| match slot.take() { Some(Ok(signed)) => Some(signed), _ => None });
                    let tokens = signed.and_then(|signed| {
                        let access = store_siwc_oauth_tokens(&vault, Some(&flow.account_id), None, &signed.tokens)?;
                        let _ = vault.set_secret(&format!("siwc_client_id:{}", flow.account_id), &signed.client);
                        let _ = vault.set_secret(&format!("siwc_subject:{}", flow.account_id), &signed.subject);
                        Some((signed.client, access))
                    });
                    flow.authorization_url = None;
                    let Some((client, access)) = tokens else {
                        flow.phase = "failed".into();
                        flow.error = flow.error.take().or(Some("native_siwc_authorization_expired".into()));
                        emit_compact_json_line(&json!({ "type": "flow", "request_id": request_id, "flow": flow.to_json() }));
                        continue;
                    };
                    let next_rev = flow.expected_account_revision.unwrap_or(0) + 1;
                    let acct = siwc_account_snapshot(&flow.account_id, &flow.display_name, next_rev, true);
                    let meta = json!({
                        "account_id": flow.account_id, "display_name": flow.display_name, "revision": next_rev,
                        "session_revision": 1, "authenticated": true, "updated_at_ms": now_ms()
                    });
                    let _ = store.set_kv("siwc_account", &meta);
                    let _ = store.set_kv(&format!("siwc_account:{}", flow.account_id), &meta);
                    upsert_siwc_model_account_record(store, &flow.account_id, &flow.display_name, next_rev, true);
                    let mut conn_snap = siwc_default_connection_snapshot(&flow.account_id, &client, next_rev);
                    attach_live_models(&mut conn_snap, &client, &access);
                    let _ = store.set_kv(&format!("siwc_connection:{}", flow.account_id), &conn_snap);
                    upsert_siwc_model_connection_record(store, &conn_snap);
                    sync_siwc_into_applied_config(store, &flow.account_id, &conn_snap, Some(&access));
                    flow.phase = "committed".into();
                    flow.account = Some(acct);
                    json!({ "type": "flow", "request_id": request_id, "flow": flow.to_json() })
                }
                None => json!({ "type": "error", "request_id": request_id, "error": "native_siwc_private_session_changed" }),
            },
            "account_status" | "models" | "discovermodels" | "refresh" | "sign_out" | "disconnect" => {
                let account_id = req.str_non_empty(&["account_id"]).unwrap_or("siwc-default").to_string();
                let expected_rev = req.i64_any(&["expected_account_revision"]).unwrap_or(1);
                let stored_meta = store.get_kv(&format!("siwc_account:{account_id}")).ok().flatten().filter(|v| !v.is_null())
                    .or_else(|| store.get_kv("siwc_account").ok().flatten().filter(|v| !v.is_null()));
                let stored_rev = stored_meta.as_ref().and_then(|m| m.i64_any(&["revision"])).unwrap_or(expected_rev).max(expected_rev);
                let mut session_rev = stored_meta.as_ref().and_then(|m| m.i64_any(&["session_revision"])).unwrap_or(1);
                let display_name = stored_meta.as_ref().and_then(|m| m.str_any(&["display_name", "email"])).unwrap_or("ChatGPT").to_string();
                let has_token = vault.get_secret(&format!("siwc_access_token:{account_id}")).ok().flatten().is_some_and(|s| !s.trim().is_empty())
                    || vault.get_secret("siwc_access_token").ok().flatten().is_some_and(|s| !s.trim().is_empty())
                    || stored_meta.as_ref().and_then(|m| m.bool_any(&["authenticated"])).unwrap_or(false);

                match op.as_str() {
                    "sign_out" | "disconnect" => {
                        let conn_id = format!("siwc-{account_id}");
                        let refresh_token = vault.get_secret(&format!("siwc_refresh_token:{account_id}")).ok().flatten().unwrap_or_default();
                        let ended = sign_in::revoke(&client_of(&vault, &account_id), &refresh_token);
                        for key in ["siwc_client_id", "siwc_subject"] { let _ = vault.delete_secret(&format!("{key}:{account_id}")); }
                        let _ = vault.delete_secret("siwc_access_token");
                        let _ = vault.delete_secret(&format!("siwc_access_token:{account_id}"));
                        let _ = vault.delete_secret("siwc_refresh_token");
                        let _ = vault.delete_secret(&format!("siwc_refresh_token:{account_id}"));
                        let _ = vault.delete_secret(&crate::config::vault_secret_key(&conn_id));
                        let next_rev = stored_rev + 1;
                        let meta = json!({
                            "account_id": account_id, "display_name": display_name, "revision": next_rev,
                            "session_revision": session_rev + 1, "authenticated": false, "updated_at_ms": now_ms()
                        });
                        let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                        let _ = store.set_kv("siwc_account", &Value::Null);
                        upsert_siwc_model_account_record(store, &account_id, &display_name, next_rev, false);
                        if let Ok(Some(mut existing_conn)) = store.get_module_record::<Value>("model_connection", &conn_id) {
                            let c_rev = existing_conn.i64_any(&["revision"]).unwrap_or(1) + 1;
                            if let Some(obj) = existing_conn.as_object_mut() {
                                obj.insert("enabled".into(), json!(false));
                                obj.insert("revision".into(), json!(c_rev));
                                obj.insert("updated_at_ms".into(), json!(now_ms()));
                            }
                            let _ = store.put_module_record("model_connection", &conn_id, &existing_conn);
                        }
                        if let Ok(Some(mut cfg)) = store.get_kv(crate::config::KV_APPLIED_CONFIG) {
                            if let Some(conns) = cfg.pointer_mut("/llm/connections").and_then(Value::as_array_mut) {
                                conns.retain(|c| c.get("id").and_then(Value::as_str) != Some(conn_id.as_str()));
                            }
                            if cfg.pointer("/llm/default_model/connection").and_then(Value::as_str) == Some(conn_id.as_str()) {
                                if let Some(llm) = cfg.get_mut("llm").and_then(Value::as_object_mut) {
                                    llm.remove("default_model");
                                }
                            }
                            let _ = store.set_kv(crate::config::KV_APPLIED_CONFIG, &cfg);
                        }
                        let mut out = siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, next_rev, session_rev + 1, false, false, Value::Null);
                        if let Some(obj) = out.as_object_mut() {
                            obj.insert("revocation_unconfirmed".into(), json!(!ended));
                        }
                        out
                    }
                    "refresh" => {
                        let rt_opt = vault.get_secret(&format!("siwc_refresh_token:{account_id}")).ok().flatten()
                            .or_else(|| vault.get_secret("siwc_refresh_token").ok().flatten()).filter(|s| !s.trim().is_empty());
                        let refreshed_ok = if let Some(rt) = rt_opt {
                            match sign_in::renew(&client_of(&vault, &account_id), &rt) {
                                Ok(tok_json) => {
                                    let ck = crate::config::vault_secret_key(&format!("siwc-{account_id}"));
                                    store_siwc_oauth_tokens(&vault, Some(&account_id), Some(&ck), &tok_json).is_some()
                                }
                                Err(_) => false,
                            }
                        } else {
                            false
                        };
                        session_rev += 1;
                        let meta = json!({
                            "account_id": account_id, "display_name": display_name, "revision": stored_rev,
                            "session_revision": session_rev, "authenticated": refreshed_ok, "updated_at_ms": now_ms()
                        });
                        let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                        siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, stored_rev, session_rev, refreshed_ok, !refreshed_ok, Value::Null)
                    }
                    "models" | "discovermodels" => {
                        if !has_token && stored_meta.is_none() {
                            if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
                                let conn_snap = bridged_chatgpt_plan_connection_snapshot(&plan, stored_rev);
                                siwc_account_reply(&request_id, &owner_id, &plan.account_id, &plan.label, stored_rev, session_rev, true, false, conn_snap)
                            } else {
                                let conn_snap = siwc_default_connection_snapshot(&account_id, "", stored_rev);
                                siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, stored_rev, session_rev, false, true, conn_snap)
                            }
                        } else {
                            let token_str = vault.get_secret(&format!("siwc_access_token:{account_id}")).ok().flatten()
                                .or_else(|| vault.get_secret("siwc_access_token").ok().flatten());
                            let client = client_of(&vault, &account_id);
                            let mut conn_snap = siwc_default_connection_snapshot(&account_id, &client, stored_rev);
                            if let Some(tok) = token_str.as_deref() { attach_live_models(&mut conn_snap, &client, tok); }
                            let _ = store.set_kv(&format!("siwc_connection:{account_id}"), &conn_snap);
                            upsert_siwc_model_account_record(store, &account_id, &display_name, stored_rev, has_token);
                            upsert_siwc_model_connection_record(store, &conn_snap);
                            sync_siwc_into_applied_config(store, &account_id, &conn_snap, token_str.as_deref());
                            siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, stored_rev, session_rev, has_token, !has_token, conn_snap)
                        }
                    }
                    _ => {
                        if !has_token && stored_meta.is_none() {
                            if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
                                siwc_account_reply(&request_id, &owner_id, &plan.account_id, &plan.label, stored_rev, session_rev, true, false, Value::Null)
                            } else {
                                siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, stored_rev, session_rev, false, true, Value::Null)
                            }
                        } else {
                            siwc_account_reply(&request_id, &owner_id, &account_id, &display_name, stored_rev, session_rev, has_token, !has_token, Value::Null)
                        }
                    }
                }
            }
            _ => json!({ "type": "error", "request_id": request_id, "error": format!("unsupported_siwc_action:{op}") }),
        };
        emit_compact_json_line(&reply);
    }
    Ok(0)
}

/// Gives the address for the browser, and keeps what comes back until `finish` asks for it.
fn spawn_siwc_callback_listener(store: &Store, client: &str, subject: &str) -> Result<(String, SiwcCallbackResult, Arc<AtomicBool>), String> {
    let (result, shutdown) = (SiwcCallbackResult::default(), Arc::new(AtomicBool::new(false)));
    let browser = nola_mcp::loopback::Loopback::open(&[0]).map_err(|e| format!("failed to open the sign-in callback on 127.0.0.1: {e}"))?;
    let flow = SignIn::new(store, browser.port(), client, subject, "").map_err(native_error)?;
    let (address, slot, stop) = (flow.address.clone(), Arc::clone(&result), Arc::clone(&shutdown));
    std::thread::spawn(move || {
        let keep = |value| if let Ok(mut slot) = slot.lock() { *slot = Some(value); };
        let back = Some("nola-account://chatgpt-complete");
        let outcome = browser.wait(Duration::from_secs(300), &stop, |address| flow.visit(address, back, |signed| { keep(Ok(signed)); Ok(()) }));
        match outcome {
            Some(Ok(())) => {}
            Some(Err(code)) => keep(Err(native_error(code))),
            None => keep(Err(native_error("authorization_expired"))),
        }
    });
    Ok((address, result, shutdown))
}

pub(super) fn upsert_siwc_model_account_record(store: &Store, account_id: &str, display_name: &str, revision: i64, connected: bool) {
    let rec = json!({
        "id": account_id, "account_id": account_id,
        "display_name": if display_name.trim().is_empty() { "ChatGPT" } else { display_name },
        "source": "nola_chatgpt",
        "credential_ref": if connected { json!(format!("siwc:{account_id}")) } else { Value::Null },
        "state": if connected { "ready" } else { "disconnected" },
        "revision": revision, "updated_at_ms": now_ms()
    });
    let _ = store.put_module_record("model_account", account_id, &rec);
}

pub(super) fn upsert_siwc_model_connection_record(store: &Store, conn_snap: &Value) {
    let Some(conn) = conn_snap.pointer("/document/connection") else { return };
    let Some(conn_id) = conn.str_any(&["id"]) else { return };
    let rev = conn_snap.i64_any(&["revision"]).unwrap_or(1);
    let mut rec = conn.clone();
    if let Some(obj) = rec.as_object_mut() {
        obj.insert("revision".into(), json!(rev));
        obj.insert("updated_at_ms".into(), json!(now_ms()));
        if let Some(cat) = conn_snap.pointer("/document/catalog") { obj.insert("catalog".into(), cat.clone()); }
        if let Some(ass) = conn_snap.pointer("/document/capability_assessments") { obj.insert("capability_assessments".into(), ass.clone()); }
    }
    let _ = store.put_module_record("model_connection", conn_id, &rec);
}
