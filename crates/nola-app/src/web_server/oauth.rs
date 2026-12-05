// SPDX-License-Identifier: Apache-2.0
//! Data-source OAuth 2.0 / PKCE authorization flows and callback handling.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use nola_llm::is_loopback_url;
use nola_modules::ModulesSuite;
use nola_store::{Store, Vault};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};
use url::Url;

use crate::config::resolve_vault_path_for_store;

use super::auth::{ct_eq, generate_hex_token_32, generate_pkce_pair, OAuthFlowState};
use super::static_assets::parse_query_str;

pub(super) fn validate_oauth_origin(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("invalid_origin");
    }
    let parsed = Url::parse(trimmed).map_err(|_| "invalid_origin")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("invalid_origin");
    }
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback_url(trimmed) => {}
        _ => return Err("invalid_origin"),
    }
    if parsed.host_str().is_none() {
        return Err("invalid_origin");
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

pub(super) fn handle_source_oauth_route(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    oauth_flows: &Mutex<BTreeMap<String, OAuthFlowState>>,
    path: &str,
    query: &str,
    body: &Value,
) -> (u16, Value) {
    let vault = Vault::open(resolve_vault_path_for_store(store)).ok();
    match path {
        "/api/model-connections/kimi-login/owners" => {
            let owners: Vec<Value> = suite
                .list_records::<Value>("source_account")
                .unwrap_or_default()
                .into_iter()
                .filter(|r| r.get("source").and_then(|v| v.as_str()) == Some("kimi"))
                .map(|r| {
                    let id = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    json!({
                        "account_id": id,
                        "revision": r.get("revision").and_then(|v| v.as_i64()).unwrap_or(1),
                        "display_name": r.get("display_name").and_then(|v| v.as_str()).unwrap_or("Kimi Code"),
                        "origin": r.get("origin").and_then(|v| v.as_str()).unwrap_or(""),
                        "server_id": r.get("server_id").and_then(|v| v.as_str()).unwrap_or("kimi-local")
                    })
                })
                .collect();
            (200, Value::Array(owners))
        }
        "/api/model-connections/opencode-login/owners" => {
            let owners: Vec<Value> = suite
                .list_records::<Value>("source_account")
                .unwrap_or_default()
                .into_iter()
                .filter(|r| r.get("source").and_then(|v| v.as_str()) == Some("opencode"))
                .map(|r| {
                    let id = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    json!({
                        "account_id": id,
                        "revision": r.get("revision").and_then(|v| v.as_i64()).unwrap_or(1),
                        "display_name": r.get("display_name").and_then(|v| v.as_str()).unwrap_or("OpenCode"),
                        "origin": r.get("origin").and_then(|v| v.as_str()).unwrap_or(""),
                        "directory": r.get("directory").and_then(|v| v.as_str()).unwrap_or("")
                    })
                })
                .collect();
            (200, Value::Array(owners))
        }
        "/api/model-connections/kimi-login/connect" => {
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let raw_origin = body
                .get("origin")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let bearer = body
                .get("server_bearer")
                .or_else(|| body.get("api_key"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if raw_origin.is_empty() || bearer.is_empty() {
                return (
                    400,
                    json!({"ok": false, "error": "origin_and_bearer_required"}),
                );
            }
            let Ok(origin) = validate_oauth_origin(raw_origin) else {
                return (
                    400,
                    json!({"ok": false, "error": "invalid_origin", "message": "origin must be https:// or loopback http://"}),
                );
            };
            if let Some(ref v) = vault {
                let _ = v.set_secret(&format!("kimi_bearer:{account_id}"), &bearer);
            }
            let prev_rev = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten()
                .and_then(|r| r.get("revision").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let rev = prev_rev + 1;
            let server_id = format!("kimi-{}", &sha256_hex(origin.as_bytes())[..8]);
            let display_name = body
                .get("display_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Kimi Code");
            let rec = json!({
                "id": account_id,
                "source": "kimi",
                "display_name": display_name,
                "origin": origin,
                "server_id": server_id,
                "revision": rev,
                "state": "idle",
                "updated_at_ms": now_ms()
            });
            let _ = suite.upsert_record("source_account", &account_id, &rec);
            (
                200,
                json!({
                    "account": { "revision": rev, "account": { "id": account_id } },
                    "origin": origin,
                    "server_id": server_id,
                    "state": "idle",
                    "flow_id": Value::Null,
                    "verification_url": Value::Null,
                    "user_code": Value::Null,
                    "poll_interval_seconds": Value::Null,
                    "inference_supported": false,
                    "cancellation_confirmed": Value::Null
                }),
            )
        }
        "/api/model-connections/kimi-login/start"
        | "/api/model-connections/kimi-login/status"
        | "/api/model-connections/kimi-login/cancel" => {
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "account_id"))
                .unwrap_or_else(new_id);
            let saved = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({"id": account_id, "revision": 1, "origin": "", "server_id": "kimi-local"}));
            let rev = saved.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            let origin = saved
                .get("origin")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let server_id = saved
                .get("server_id")
                .and_then(|v| v.as_str())
                .unwrap_or("kimi-local")
                .to_string();
            let flow_id_in = body
                .get("flow_id")
                .or_else(|| body.get("request_id"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let mut flows = oauth_flows.lock().unwrap_or_else(|e| e.into_inner());
            if path.ends_with("/start") {
                let flow_id = new_id();
                let (_verifier, challenge) = generate_pkce_pair();
                let csrf_state = generate_hex_token_32();
                let user_code = format!(
                    "{}-{}",
                    csrf_state[..4].to_ascii_uppercase(),
                    csrf_state[4..8].to_ascii_uppercase()
                );
                let base_origin = if origin.is_empty() {
                    "https://kimi.moonshot.cn".to_string()
                } else {
                    origin.trim_end_matches('/').to_string()
                };
                let verification_url = format!(
                    "{base_origin}/oauth/device?user_code={user_code}&code_challenge={challenge}&code_challenge_method=S256&state={csrf_state}"
                );
                let flow = OAuthFlowState {
                    request_id: flow_id.clone(),
                    account_id: account_id.clone(),
                    provider: "kimi".into(),
                    method: 0,
                    state: "pending".into(),
                    csrf_state,
                    code_challenge: challenge,
                    authorization_url: Some(verification_url.clone()),
                    verification_url: Some(verification_url.clone()),
                    user_code: Some(user_code.clone()),
                    callback_mode: Some("device_code".into()),
                    instructions: Some("Open verification URL and enter the user code.".into()),
                    poll_interval_seconds: Some(5),
                    cancellation_confirmed: None,
                    expires_at_ms: now_ms().saturating_add(600_000),
                };
                flows.insert(flow_id.clone(), flow);
                (
                    200,
                    json!({
                        "account": { "revision": rev, "account": { "id": account_id } },
                        "origin": origin,
                        "server_id": server_id,
                        "state": "pending",
                        "flow_id": flow_id,
                        "verification_url": verification_url,
                        "user_code": user_code,
                        "poll_interval_seconds": 5,
                        "inference_supported": false,
                        "cancellation_confirmed": Value::Null
                    }),
                )
            } else if path.ends_with("/cancel") {
                let fid = flow_id_in.unwrap_or_default();
                let mut cancelled_fid = fid.clone();
                let confirmed = if !fid.is_empty() {
                    if let Some(flow) = flows.get_mut(&fid) {
                        flow.state = "cancelled".into();
                        flow.verification_url = None;
                        flow.user_code = None;
                        flow.poll_interval_seconds = None;
                        flow.cancellation_confirmed = Some(true);
                    }
                    true
                } else if let Some((k, flow)) = flows
                    .iter_mut()
                    .rev()
                    .find(|(_, f)| f.account_id == account_id && f.state == "pending")
                {
                    cancelled_fid = k.clone();
                    flow.state = "cancelled".into();
                    flow.verification_url = None;
                    flow.user_code = None;
                    flow.poll_interval_seconds = None;
                    flow.cancellation_confirmed = Some(true);
                    true
                } else {
                    true
                };
                (
                    200,
                    json!({
                        "account": { "revision": rev, "account": { "id": account_id } },
                        "origin": origin,
                        "server_id": server_id,
                        "state": "cancelled",
                        "flow_id": if cancelled_fid.is_empty() { Value::Null } else { json!(cancelled_fid) },
                        "verification_url": Value::Null,
                        "user_code": Value::Null,
                        "poll_interval_seconds": Value::Null,
                        "inference_supported": false,
                        "cancellation_confirmed": confirmed
                    }),
                )
            } else {
                let target_key = flow_id_in
                    .as_deref()
                    .filter(|id| flows.contains_key(*id))
                    .map(ToString::to_string)
                    .or_else(|| {
                        flows
                            .iter()
                            .rev()
                            .find(|(_, f)| f.account_id == account_id)
                            .map(|(k, _)| k.clone())
                    });
                match target_key.and_then(|k| flows.get_mut(&k)) {
                    Some(f) => {
                        if f.state == "pending" && now_ms() >= f.expires_at_ms {
                            f.state = "expired".into();
                            f.verification_url = None;
                            f.user_code = None;
                            f.poll_interval_seconds = None;
                        }
                        (
                            200,
                            json!({
                                "account": { "revision": rev, "account": { "id": account_id } },
                                "origin": origin,
                                "server_id": server_id,
                                "state": f.state,
                                "flow_id": f.request_id,
                                "verification_url": f.verification_url,
                                "user_code": f.user_code,
                                "poll_interval_seconds": f.poll_interval_seconds,
                                "inference_supported": false,
                                "cancellation_confirmed": f.cancellation_confirmed
                            }),
                        )
                    }
                    None => (
                        200,
                        json!({
                            "account": { "revision": rev, "account": { "id": account_id } },
                            "origin": origin,
                            "server_id": server_id,
                            "state": "idle",
                            "flow_id": Value::Null,
                            "verification_url": Value::Null,
                            "user_code": Value::Null,
                            "poll_interval_seconds": Value::Null,
                            "inference_supported": false,
                            "cancellation_confirmed": Value::Null
                        }),
                    ),
                }
            }
        }
        "/api/model-connections/opencode-login/connect"
        | "/api/model-connections/opencode-login/inspect" => {
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "account_id"))
                .unwrap_or_else(new_id);
            let existing = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten();
            let (origin, directory, rev) = if path.ends_with("/connect") {
                let raw_origin = body
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let directory = body
                    .get("directory")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let password = body
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if raw_origin.is_empty() {
                    return (400, json!({"ok": false, "error": "origin_required"}));
                }
                let Ok(origin) = validate_oauth_origin(raw_origin) else {
                    return (
                        400,
                        json!({"ok": false, "error": "invalid_origin", "message": "origin must be https:// or loopback http://"}),
                    );
                };
                if !password.is_empty() {
                    if let Some(ref v) = vault {
                        let _ = v.set_secret(&format!("opencode_password:{account_id}"), password);
                    }
                }
                let rev = existing
                    .as_ref()
                    .and_then(|r| r.get("revision").and_then(|v| v.as_i64()))
                    .unwrap_or(0)
                    + 1;
                let rec = json!({
                    "id": account_id,
                    "source": "opencode",
                    "display_name": body.get("display_name").and_then(|v| v.as_str()).unwrap_or("OpenCode"),
                    "origin": origin,
                    "directory": directory,
                    "username": body.get("username").and_then(|v| v.as_str()).unwrap_or("opencode"),
                    "revision": rev,
                    "state": "idle",
                    "updated_at_ms": now_ms()
                });
                let _ = suite.upsert_record("source_account", &account_id, &rec);
                (origin, directory, rev)
            } else {
                let Some(ex) = existing else {
                    return (
                        404,
                        json!({"ok": false, "error": "opencode_owner_not_found"}),
                    );
                };
                (
                    ex.get("origin")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    ex.get("directory")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    ex.get("revision").and_then(|v| v.as_i64()).unwrap_or(1),
                )
            };
            let methods = json!([
                {
                    "provider": "opencode",
                    "method": 0,
                    "binding": "pkce-oauth",
                    "declaration": {
                        "type": "oauth",
                        "label": "PKCE OAuth Authorization Code",
                        "prompts": []
                    }
                }
            ]);
            (
                200,
                json!({
                    "account": { "revision": rev, "account": { "id": account_id } },
                    "origin": origin,
                    "directory": directory,
                    "state": "idle",
                    "methods": methods
                }),
            )
        }
        "/api/model-connections/opencode-login/authorize" => {
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .unwrap_or("opencode")
                .to_string();
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let provider = body
                .get("provider")
                .and_then(|v| v.as_str())
                .unwrap_or("opencode")
                .to_string();
            let method_idx = body.get("method").and_then(|v| v.as_i64()).unwrap_or(0);
            let (_verifier, challenge) = generate_pkce_pair();
            let csrf_state = generate_hex_token_32();
            let origin = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten()
                .and_then(|r| {
                    r.get("origin")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "http://127.0.0.1:4096".to_string());
            let auth_url = format!(
                "{}/oauth/authorize?response_type=code&code_challenge={challenge}&code_challenge_method=S256&state={csrf_state}",
                origin.trim_end_matches('/')
            );
            let flow = OAuthFlowState {
                request_id: request_id.clone(),
                account_id,
                provider: provider.clone(),
                method: method_idx,
                state: "pending".into(),
                csrf_state: csrf_state.clone(),
                code_challenge: challenge,
                authorization_url: Some(auth_url.clone()),
                verification_url: None,
                user_code: None,
                callback_mode: Some("code".into()),
                instructions: Some("Complete authorization and paste the returned code.".into()),
                poll_interval_seconds: None,
                cancellation_confirmed: None,
                expires_at_ms: now_ms().saturating_add(600_000),
            };
            oauth_flows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(request_id.clone(), flow);
            (
                200,
                json!({
                    "request_id": request_id,
                    "provider": provider,
                    "method": method_idx,
                    "state": "pending",
                    "oauth_state": csrf_state,
                    "state_token": csrf_state,
                    "authorization_url": auth_url,
                    "callback_mode": "code",
                    "instructions": "Complete authorization and paste the returned code."
                }),
            )
        }
        "/api/model-connections/opencode-login/callback" => {
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "request_id"))
                .unwrap_or_default();
            let provided_state = body
                .get("state")
                .or_else(|| body.get("oauth_state"))
                .or_else(|| body.get("state_token"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| {
                    parse_query_str(query, "state")
                        .or_else(|| parse_query_str(query, "oauth_state"))
                        .or_else(|| parse_query_str(query, "state_token"))
                })
                .unwrap_or_default();
            let code = body
                .get("code")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "code"))
                .unwrap_or_default();
            if provided_state.trim().is_empty() {
                return (
                    400,
                    json!({"ok": false, "error": "invalid_oauth_state", "message": "full OAuth CSRF state is required"}),
                );
            }
            let mut flow = {
                let mut flows = oauth_flows.lock().unwrap_or_else(|e| e.into_inner());
                let matched_key = if !request_id.is_empty() && flows.contains_key(&request_id) {
                    Some(request_id.clone())
                } else {
                    flows
                        .iter()
                        .find(|(_, f)| ct_eq(&f.csrf_state, provided_state.trim()))
                        .map(|(k, _)| k.clone())
                };
                let Some(flow_key) = matched_key else {
                    return (404, json!({"ok": false, "error": "oauth_flow_not_found"}));
                };
                let Some(existing) = flows.get(&flow_key) else {
                    return (404, json!({"ok": false, "error": "oauth_flow_not_found"}));
                };
                if now_ms() > existing.expires_at_ms {
                    flows.remove(&flow_key);
                    return (
                        400,
                        json!({"ok": false, "error": "oauth_flow_expired", "message": "OAuth authorization flow has expired"}),
                    );
                }
                // Always require constant-time full-state verification even when request_id is supplied!
                if !ct_eq(&existing.csrf_state, provided_state.trim()) {
                    return (
                        400,
                        json!({"ok": false, "error": "invalid_oauth_state", "message": "OAuth CSRF state verification failed"}),
                    );
                }
                if code.trim().is_empty() {
                    return (
                        400,
                        json!({"ok": false, "error": "authorization_code_required"}),
                    );
                }
                let Some(consumed) = flows.remove(&flow_key) else {
                    return (404, json!({"ok": false, "error": "oauth_flow_not_found"}));
                };
                consumed
            };
            if let Some(ref v) = vault {
                let _ = v.set_secret(
                    &format!("source_account_token:{}", flow.account_id),
                    code.trim(),
                );
            }
            flow.state = "source_callback_completed".into();
            flow.authorization_url = None;
            flow.instructions = None;
            (
                200,
                json!({
                    "request_id": flow.request_id,
                    "provider": flow.provider,
                    "method": flow.method,
                    "state": flow.state,
                    "authorization_url": Value::Null,
                    "callback_mode": flow.callback_mode,
                    "instructions": Value::Null
                }),
            )
        }
        "/api/model-connections/opencode-login/forget" => {
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let removed = oauth_flows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
            let provider = removed
                .as_ref()
                .map(|f| f.provider.as_str())
                .unwrap_or("opencode");
            let method_idx = removed.as_ref().map(|f| f.method).unwrap_or(0);
            (
                200,
                json!({
                    "ok": true,
                    "forgotten": true,
                    "request_id": request_id,
                    "provider": provider,
                    "method": method_idx,
                    "state": "idle",
                    "authorization_url": Value::Null,
                    "callback_mode": Value::Null,
                    "instructions": Value::Null
                }),
            )
        }
        "/api/model-connections/source-login/start" => {
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let display_name = body
                .get("display_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Codex");
            let source_kind = body
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("codex");
            let (_verifier, challenge) = generate_pkce_pair();
            let csrf_state = generate_hex_token_32();
            let auth_url = format!(
                "https://auth.openai.com/oauth/authorize?response_type=code&code_challenge={challenge}&code_challenge_method=S256&state={csrf_state}"
            );
            let prev_rev = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten()
                .and_then(|r| r.get("revision").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let rev = prev_rev + 1;
            let account_rec = json!({
                "id": account_id,
                "source": source_kind,
                "display_name": display_name,
                "revision": rev,
                "state": "pending",
                "updated_at_ms": now_ms()
            });
            let _ = suite.upsert_record("source_account", &account_id, &account_rec);
            let flow = OAuthFlowState {
                request_id: request_id.clone(),
                account_id: account_id.clone(),
                provider: source_kind.into(),
                method: 0,
                state: "pending".into(),
                csrf_state,
                code_challenge: challenge.clone(),
                authorization_url: Some(auth_url.clone()),
                verification_url: None,
                user_code: None,
                callback_mode: Some("loopback".into()),
                instructions: Some("Complete PKCE authorization in browser.".into()),
                poll_interval_seconds: Some(2),
                cancellation_confirmed: None,
                expires_at_ms: now_ms().saturating_add(600_000),
            };
            oauth_flows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(request_id.clone(), flow);
            (
                200,
                json!({
                    "request_id": request_id,
                    "state": "pending",
                    "authorization_url": auth_url,
                    "pkce_challenge": challenge,
                    "pkce_method": "S256",
                    "inference_supported": false,
                    "account": {
                        "revision": rev,
                        "account": {
                            "id": account_id,
                            "display_name": display_name,
                            "source": source_kind
                        }
                    }
                }),
            )
        }
        "/api/model-connections/source-login/status" => {
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "request_id"))
                .unwrap_or_default();
            let account_id = body
                .get("account_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| parse_query_str(query, "account_id"))
                .unwrap_or_default();
            let flows = oauth_flows.lock().unwrap_or_else(|e| e.into_inner());
            let flow = flows.get(&request_id).or_else(|| {
                (!account_id.is_empty())
                    .then(|| flows.values().rev().find(|f| f.account_id == account_id))
                    .flatten()
            });
            let eff_account_id = flow.map(|f| f.account_id.clone()).unwrap_or(account_id);
            let acct_val = suite
                .get_record::<Value>("source_account", &eff_account_id)
                .ok()
                .flatten()
                .map(|r| {
                    json!({
                        "revision": r.get("revision").and_then(|v| v.as_i64()).unwrap_or(1),
                        "account": {
                            "id": eff_account_id,
                            "display_name": r.get("display_name").and_then(|v| v.as_str()).unwrap_or("Account"),
                            "source": r.get("source").and_then(|v| v.as_str()).unwrap_or("codex")
                        }
                    })
                });
            match flow {
                Some(f) => (
                    200,
                    json!({
                        "request_id": f.request_id,
                        "state": f.state,
                        "authorization_url": if f.state == "pending" {
                            f.authorization_url.as_ref().map(|u| json!(u)).unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        },
                        "pkce_challenge": f.code_challenge,
                        "inference_supported": false,
                        "account": acct_val
                    }),
                ),
                None => (
                    200,
                    json!({
                        "request_id": request_id,
                        "state": if acct_val.is_some() { "authenticated_source_only" } else { "starting" },
                        "authorization_url": Value::Null,
                        "inference_supported": false,
                        "account": acct_val
                    }),
                ),
            }
        }
        "/api/model-connections/source-login/cancel" => {
            let request_id = body
                .get("request_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut flows = oauth_flows.lock().unwrap_or_else(|e| e.into_inner());
            let acct_id = if let Some(f) = flows.get_mut(&request_id) {
                f.state = "cancelled".into();
                f.authorization_url = None;
                f.cancellation_confirmed = Some(true);
                f.account_id.clone()
            } else {
                body.get("account_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let acct_val = suite
                .get_record::<Value>("source_account", &acct_id)
                .ok()
                .flatten()
                .map(|r| {
                    json!({
                        "revision": r.get("revision").and_then(|v| v.as_i64()).unwrap_or(1),
                        "account": {
                            "id": acct_id,
                            "display_name": r.get("display_name").and_then(|v| v.as_str()).unwrap_or("Account"),
                            "source": r.get("source").and_then(|v| v.as_str()).unwrap_or("codex")
                        }
                    })
                });
            (
                200,
                json!({
                    "request_id": request_id,
                    "state": "cancelled",
                    "cancelled": true,
                    "authorization_url": Value::Null,
                    "inference_supported": false,
                    "account": acct_val
                }),
            )
        }
        "/api/model-connections/source-accounts/bind" => {
            let account_id = body
                .get("account_id")
                .or_else(|| body.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let token = body
                .get("token")
                .or_else(|| body.get("access_token"))
                .or_else(|| body.get("api_key"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let (Some(tok), Some(v)) = (token, vault.as_ref()) {
                let _ = v.set_secret(&format!("source_account_token:{account_id}"), tok);
            }
            let prev = suite
                .get_record::<Value>("source_account", &account_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({"id": account_id, "source": "codex", "display_name": account_id, "path": ""}));
            let rev = prev.get("revision").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
            let display_name = body
                .get("display_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    prev.get("display_name")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| account_id.clone());
            let source = body
                .get("source")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    prev.get("source")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| "codex".to_string());
            let cred_path = body
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .map(ToString::to_string)
                .or_else(|| {
                    prev.get("path")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .unwrap_or_default();
            let has_cred =
                token.is_some() || (!cred_path.is_empty() && Path::new(&cred_path).exists());
            let login_state = if has_cred {
                "authenticated_source_only"
            } else {
                "unauthenticated"
            };
            let user_action = if has_cred {
                "use_explicit_api_key_connection_for_inference"
            } else if source == "kimi_code" {
                "login_in_kimi_code_then_refresh"
            } else {
                "login_in_codex_then_refresh"
            };
            let mut rec = prev;
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("id".into(), json!(account_id));
                obj.insert("display_name".into(), json!(display_name));
                obj.insert("source".into(), json!(source));
                obj.insert("path".into(), json!(cred_path));
                obj.insert("revision".into(), json!(rev));
                obj.insert("state".into(), json!(login_state));
                obj.insert("updated_at_ms".into(), json!(now_ms()));
                if let Some(conn_id) = body.get("connection_id").and_then(|v| v.as_str()) {
                    obj.insert("connection_id".into(), json!(conn_id));
                }
            }
            let _ = suite.upsert_record("source_account", &account_id, &rec);
            (
                200,
                json!({
                    "ok": true,
                    "bound": true,
                    "account": {
                        "revision": rev,
                        "account": {
                            "id": account_id,
                            "display_name": display_name,
                            "source": source,
                            "path": cred_path
                        }
                    },
                    "login_state": login_state,
                    "inference_supported": false,
                    "user_action": user_action,
                    "expires_at_ms": Value::Null
                }),
            )
        }
        "/api/model-connections/source-accounts/refresh" => {
            let account_id = body
                .get("account_id")
                .or_else(|| body.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(mut rec) = suite
                .get_record::<Value>("source_account", account_id)
                .ok()
                .flatten()
            else {
                return (
                    404,
                    json!({"ok": false, "error": "source_account_not_found"}),
                );
            };
            let has_token = vault.as_ref().is_some_and(|v| {
                v.get_secret(&format!("source_account_token:{account_id}"))
                    .ok()
                    .flatten()
                    .is_some()
                    || v.get_secret(&format!("kimi_bearer:{account_id}"))
                        .ok()
                        .flatten()
                        .is_some()
                    || v.get_secret(&format!("opencode_password:{account_id}"))
                        .ok()
                        .flatten()
                        .is_some()
            });
            let display_name = rec
                .get("display_name")
                .and_then(|v| v.as_str())
                .unwrap_or(account_id)
                .to_string();
            let source = rec
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("codex")
                .to_string();
            let cred_path = rec
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let has_cred = has_token || (!cred_path.is_empty() && Path::new(&cred_path).exists());
            let login_state = if has_cred {
                "authenticated_source_only"
            } else {
                "unauthenticated"
            };
            let user_action = if has_cred {
                "use_explicit_api_key_connection_for_inference"
            } else if source == "kimi_code" {
                "login_in_kimi_code_then_refresh"
            } else {
                "login_in_codex_then_refresh"
            };
            let rev = rec.get("revision").and_then(|v| v.as_i64()).unwrap_or(1) + 1;
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("revision".into(), json!(rev));
                obj.insert("has_token".into(), json!(has_token));
                obj.insert("state".into(), json!(login_state));
                obj.insert("refreshed_at_ms".into(), json!(now_ms()));
            }
            let _ = suite.upsert_record("source_account", account_id, &rec);
            (
                200,
                json!({
                    "ok": true,
                    "refreshed": true,
                    "has_token": has_token,
                    "account": {
                        "revision": rev,
                        "account": {
                            "id": account_id,
                            "display_name": display_name,
                            "source": source,
                            "path": cred_path
                        }
                    },
                    "login_state": login_state,
                    "inference_supported": false,
                    "user_action": user_action,
                    "expires_at_ms": Value::Null
                }),
            )
        }
        _ => (404, json!({"ok": false, "error": "not_found"})),
    }
}
