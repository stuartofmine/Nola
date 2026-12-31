// SPDX-License-Identifier: AGPL-3.0-only
//! Messaging channel gateway routing, worker reconciliation, and webhook secret normalization.

use crate::json_args::JsonValueExt;
use crate::web_api::normalize_messaging_channel;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use nola_llm::is_loopback_url;
use nola_modules::automations_messaging::{spawn_messaging_channel_worker_with_tools, update_messaging_worker};
use nola_modules::ModulesSuite;
use nola_store::{Store, Vault};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::config::{
    explicit_model, load_active_config, resolve_model_route,
    resolve_vault_path_for_store,
};

use super::auth::{ct_eq, extract_bearer_token, header_value, method_as_str, MAX_HTTP_BODY_BYTES};
use super::interactions::ChannelReader;
use super::static_assets::{percent_decode_path, respond_json};

pub(super) const MAX_GATEWAY_ATTEMPTS: usize = 200;

pub(super) fn is_inbound_webhook_path(path: &str) -> bool {
    (path.starts_with("/api/messaging-channels/") && path.ends_with("/inbound"))
        || path.starts_with("/api/messaging/webhooks/")
        || path.starts_with("/v1/channels/webhook/")
        || path.starts_with("/api/v1/channels/webhook/")
}

fn has_enabled_native_im_channel(store: &Store) -> bool {
    let channels: Vec<Value> = store
        .list_module_records("messaging_channel")
        .unwrap_or_default();
    channels.iter().any(|ch| {
        let enabled = ch.bool_any(&["enabled"]).unwrap_or(false);
        let kind = ch.str_or(&["kind"], "").trim().to_ascii_lowercase();
        enabled && matches!(kind.as_str(), "telegram" | "feishu" | "lark" | "weixin" | "wechat")
    })
}

pub(super) fn reconcile_messaging_worker(
    worker_slot: &Mutex<Option<Arc<AtomicBool>>>,
    store: &Store,
    workspace_root: &Path,
) -> bool {
    let mut guard = worker_slot.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(saved) = store.get_kv("messaging_channel_worker") else { return guard.is_some() };
    let preference = saved.as_ref().and_then(|s| s.bool_any(&["enabled"]));
    let should_run = match preference {
        Some(enabled) => enabled,
        None if has_enabled_native_im_channel(store) => {
            // Never override an explicit pause, even if a channel changed concurrently.
            update_messaging_worker(store, |fields| {
                fields.entry("enabled").or_insert(json!(true));
                Ok(())
            }).is_ok_and(|v| v["enabled"] == true)
        }
        None => false,
    };
    if should_run {
        // Keep existing worker alive so ImGatewaySupervisor hot-reconciles channel
        // additions/removals without dropping already-connected WS/long-poll sessions.
        if guard.is_some() {
            return true;
        }
        let stop_flag = Arc::new(AtomicBool::new(false));
        let vault_arc = Vault::open(resolve_vault_path_for_store(store))
            .ok()
            .map(Arc::new);
        let store_for_route = store.clone();
        let extra_tools: nola_modules::im_gateway::ExtraToolsHook =
            Arc::new(|st, registry| {
                crate::register_media_generation_tools(registry, Arc::new(st.clone()), None);
            });
        let _handle = spawn_messaging_channel_worker_with_tools(
            store.clone(),
            vault_arc,
            move || {
                let cfg = load_active_config(&store_for_route);
                resolve_model_route(&cfg).ok()
            },
            workspace_root.to_path_buf(),
            Arc::clone(&stop_flag),
            Some(extra_tools),
        );
        *guard = Some(stop_flag);
        true
    } else {
        if let Some(prev) = guard.take() {
            prev.store(true, Ordering::Relaxed);
        }
        false
    }
}

pub(super) fn handle_gateway_route(
    req: Request,
    store: &Store,
    suite: &Arc<ModulesSuite>,
    method: &Method,
    path: &str,
    query: &str,
    raw_body: &[u8],
) {
    let enabled = store
        .get_kv("model_gateway_access")
        .ok()
        .flatten()
        .and_then(|v| v.bool_any(&["enabled"]))
        .unwrap_or(false);
    let expected_hash = store
        .get_kv("gateway_token_hash")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(ToString::to_string))
        .unwrap_or_default();
    let supplied = extract_bearer_token(&req).unwrap_or("");
    let supplied_hash = sha256_hex(supplied.as_bytes());
    if !enabled
        || expected_hash.is_empty()
        || supplied.is_empty()
        || !ct_eq(&supplied_hash, &expected_hash)
    {
        let _ = respond_json(
            req,
            401,
            &json!({"error": {"message": "invalid or disabled gateway bearer token", "type": "authentication_error"}}),
        );
        return;
    }

    let Some(suffix) = path.strip_prefix("/gateway/v1") else {
        let _ = respond_json(
            req,
            400,
            &json!({"error": {"message": "invalid gateway path"}}),
        );
        return;
    };
    let decoded_suffix = percent_decode_path(suffix);
    if !suffix.starts_with('/')
        || suffix.starts_with("//")
        || decoded_suffix.starts_with("//")
        || suffix.contains("..")
        || decoded_suffix.contains("..")
        || suffix.contains('\\')
        || decoded_suffix.contains('\\')
        || suffix.contains('\0')
        || decoded_suffix.contains('\0')
        || suffix.contains('@')
        || decoded_suffix.contains('@')
    {
        let _ = respond_json(
            req,
            400,
            &json!({"error": {"message": "invalid gateway path"}}),
        );
        return;
    }

    let cfg = load_active_config(store);
    if *method == Method::Get && path == "/gateway/v1/models" {
        let mut data: Vec<Value> = Vec::new();
        for conn in &cfg.llm.connections {
            for m in &conn.models {
                data.push(json!({
                    "id": format!("{}:{}", conn.id, m.id),
                    "object": "model",
                    "owned_by": conn.id
                }));
            }
        }
        let attempt_id = new_id();
        let _ = suite.upsert_record(
            "gateway_attempt",
            &attempt_id,
            &json!({
                "id": attempt_id,
                "profile_id": "gateway:models",
                "path": path,
                "outcome": "succeeded",
                "status": 200,
                "usage": Value::Null,
                "created_at_ms": now_ms()
            }),
        );
        let _ = respond_json(req, 200, &json!({"object": "list", "data": data}));
        return;
    }

    // Unlisted provider names pass through, but a failed binding must never
    // reach the default account with the original request body.
    let reject_model = || json!({"error": {
        "type": "invalid_request_error", "code": "model_not_configured",
        "message": "model_not_configured", "param": "model"
    }});
    let mut selected = None;
    let mut forward_body = raw_body.to_vec();
    if let Ok(mut parsed_body) = serde_json::from_slice::<Value>(raw_body) {
        if let Some(req_model) = parsed_body.str_non_empty(&["model"])
            .map(ToString::to_string)
        {
            let selection = match explicit_model(store, &cfg, &req_model) {
                Ok(selection) => selection,
                Err(_) => {
                    let _ = respond_json(req, 400, &reject_model());
                    return;
                }
            };
            if let Some((conn_id, model_id)) = selection {
                let Ok(route) = cfg.selected_route(Some(&conn_id), Some(&model_id)) else {
                    let _ = respond_json(req, 400, &reject_model());
                    return;
                };
                selected = Some(route);
                if model_id != req_model {
                    if let Some(obj) = parsed_body.as_object_mut() {
                        obj.insert("model".into(), json!(model_id));
                    }
                    if let Ok(rewritten) = serde_json::to_vec(&parsed_body) {
                        forward_body = rewritten;
                    }
                }
            }
        }
    }

    let mut route = match selected.map_or_else(|| resolve_model_route(&cfg), Ok) {
        Ok(r) => r,
        Err(e) => {
            let attempt_id = new_id();
            let _ = suite.upsert_record(
                "gateway_attempt",
                &attempt_id,
                &json!({
                    "id": attempt_id,
                    "profile_id": "unconfigured",
                    "path": path,
                    "outcome": "failed",
                    "status": 503,
                    "usage": Value::Null,
                    "error": e,
                    "created_at_ms": now_ms()
                }),
            );
            let _ = respond_json(req, 503, &json!({"error": {"message": e}}));
            return;
        }
    };
    if crate::config::check_model_binding(store, &route.connection_id, &route.endpoint, &route.model).is_err() {
        let _ = respond_json(req, 400, &reject_model());
        return;
    }
    crate::config::ensure_fresh_route_credentials(store, &mut route);
    route.data_tier = nola_store::data_tier::connection_tier(store, &route.connection_id).ok().flatten();
    let forward_body = if !matches!(method, Method::Get | Method::Head | Method::Options) && !forward_body.is_empty() {
        if let Ok(mut parsed_body) = serde_json::from_slice::<Value>(&forward_body) {
            if route.receives_only_chat_text() {
                // Enforce StrictIsolated (`chat_text_only`) on gateway reverse proxy requests too.
                if let Some(obj) = parsed_body.as_object_mut() {
                    obj.remove("tools");
                    obj.remove("tool_choice");
                }
            }
            let secrets: Vec<&str> = if route.api_key.trim().is_empty() {
                Vec::new()
            } else {
                vec![route.api_key.as_str()]
            };
            nola_llm::privacy::PrivacyRedactor::default().redact_json_value_for_endpoint(
                &mut parsed_body,
                &route.endpoint,
                &secrets,
            );
            serde_json::to_vec(&parsed_body).unwrap_or(forward_body)
        } else {
            forward_body
        }
    } else {
        forward_body
    };

    let Ok(endpoint_url) = url::Url::parse(&route.endpoint) else {
        let _ = respond_json(
            req,
            502,
            &json!({"error": {"message": "invalid configured upstream endpoint"}}),
        );
        return;
    };
    let base = route.endpoint.trim_end_matches('/');
    let upstream_url = if query.is_empty() {
        format!("{base}{suffix}")
    } else {
        format!("{base}{suffix}?{query}")
    };
    let Ok(parsed_upstream) = url::Url::parse(&upstream_url) else {
        let _ = respond_json(
            req,
            400,
            &json!({"error": {"message": "invalid gateway upstream url"}}),
        );
        return;
    };
    if parsed_upstream.scheme() != endpoint_url.scheme()
        || parsed_upstream.host_str() != endpoint_url.host_str()
        || parsed_upstream.port_or_known_default() != endpoint_url.port_or_known_default()
        || parsed_upstream.username() != endpoint_url.username()
        || parsed_upstream.password() != endpoint_url.password()
    {
        let _ = respond_json(
            req,
            400,
            &json!({"error": {"message": "gateway upstream host mismatch"}}),
        );
        return;
    }
    let wire_proto = route.protocol.as_str();
    let catalog_key = format!("{wire_proto}:{}", route.model);
    let profile_id = format!("{}:{catalog_key}", route.connection_id);
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(&upstream_url) {
        builder = builder.no_proxy();
    }
    let Ok(client) = builder.build() else {
        let _ = respond_json(req, 500, &json!({"error": "failed to build proxy client"}));
        return;
    };

    let reqwest_method = reqwest::Method::from_bytes(method_as_str(method).as_bytes())
        .unwrap_or(reqwest::Method::POST);
    let mut proxy_req = client.request(reqwest_method, &upstream_url);
    if !matches!(method, Method::Get | Method::Head | Method::Options) && !forward_body.is_empty() {
        let ct_in = header_value(&req, "content-type").unwrap_or("application/json");
        proxy_req = proxy_req.header("Content-Type", ct_in).body(forward_body);
    }
    if !route.api_key.trim().is_empty() {
        if path == "/gateway/v1/messages" {
            proxy_req = proxy_req
                .header("x-api-key", route.api_key.trim())
                .header("anthropic-version", "2023-06-01");
        } else if route.protocol == nola_types::ModelProtocol::Gemini {
            proxy_req = proxy_req.header("x-goog-api-key", route.api_key.trim());
        } else {
            proxy_req = proxy_req.bearer_auth(route.api_key.trim());
        }
    }

    let attempt_id = new_id();
    match proxy_req.send() {
        Ok(mut resp) => {
            let status_code = resp.status().as_u16();
            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json")
                .to_string();
            let header =
                Header::from_bytes(&b"Content-Type"[..], ct.as_bytes()).unwrap_or_else(|_| {
                    Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap()
                });
            let outcome = if (200..300).contains(&status_code) {
                "succeeded"
            } else {
                "failed"
            };
            // Stream live SSE responses chunk-by-chunk with bounded backpressure so slow consumers cannot OOM host RAM.
            if ct.to_ascii_lowercase().starts_with("text/event-stream") {
                let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
                let suite_c = Arc::clone(suite);
                let attempt_id_c = attempt_id.clone();
                let profile_id_c = profile_id.clone();
                let catalog_key_c = catalog_key.clone();
                let path_c = path.to_string();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    loop {
                        match resp.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if tx.send(buf[..n].to_vec()).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = suite_c.upsert_record(
                        "gateway_attempt",
                        &attempt_id_c,
                        &json!({
                            "id": attempt_id_c,
                            "profile_id": profile_id_c,
                            "catalog_key": catalog_key_c,
                            "path": path_c,
                            "outcome": outcome,
                            "status": status_code,
                            "usage": Value::Null,
                            "created_at_ms": now_ms()
                        }),
                    );
                });
                let headers = vec![
                    header,
                    Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap(),
                ];
                let response = Response::new(
                    StatusCode(status_code),
                    headers,
                    ChannelReader::new(rx).without_keepalive(),
                    None,
                    None,
                );
                let _ = req.respond(response);
                return;
            }

            let mut resp_bytes = Vec::new();
            let _ = resp
                .by_ref()
                .take(MAX_HTTP_BODY_BYTES)
                .read_to_end(&mut resp_bytes);
            let parsed_usage = serde_json::from_slice::<Value>(&resp_bytes)
                .ok()
                .and_then(|v| v.get("usage").cloned())
                .map(|u| {
                    json!({
                        "input_tokens": u.u64_any(&["prompt_tokens", "input_tokens"]),
                        "output_tokens": u.u64_any(&["completion_tokens", "output_tokens"])
                    })
                })
                .unwrap_or(Value::Null);
            let _ = suite.upsert_record(
                "gateway_attempt",
                &attempt_id,
                &json!({
                    "id": attempt_id,
                    "profile_id": profile_id,
                    "catalog_key": catalog_key,
                    "path": path,
                    "outcome": outcome,
                    "status": status_code,
                    "usage": parsed_usage,
                    "created_at_ms": now_ms()
                }),
            );
            let response = Response::from_data(resp_bytes)
                .with_status_code(StatusCode(status_code))
                .with_header(header);
            let _ = req.respond(response);
        }
        Err(e) => {
            let _ = suite.upsert_record(
                "gateway_attempt",
                &attempt_id,
                &json!({
                    "id": attempt_id,
                    "profile_id": profile_id,
                    "catalog_key": catalog_key,
                    "path": path,
                    "outcome": "failed",
                    "status": 502,
                    "usage": Value::Null,
                    "error": e.to_string(),
                    "created_at_ms": now_ms()
                }),
            );
            let _ = respond_json(req, 502, &json!({"error": {"message": e.to_string()}}));
        }
    }
}

fn messaging_worker_snapshot(saved: &Value) -> Value {
    let mut out = crate::web_api::messaging_worker_settings(saved);
    out["poll_interval_secs"] = out["poll_seconds"].clone();
    if let Some(time) = saved.get("last_heartbeat_ms").or_else(|| saved.get("heartbeat_at_ms")) {
        out["heartbeat_at_ms"] = time.clone();
    }
    for key in ["polls", "messages_processed", "outbound_sent", "last_error"] {
        if let Some(value) = saved.get(key) { out[key] = value.clone(); }
    }
    out
}

pub(super) fn load_messaging_worker_snapshot(store: &Store) -> Result<Value, nola_store::StoreError> {
    let saved = store.get_kv("messaging_channel_worker")?.unwrap_or_else(|| json!({}));
    Ok(messaging_worker_snapshot(&saved))
}

pub(super) fn save_messaging_worker_settings(store: &Store, body: &Value) -> Result<Value, (u16, &'static str)> {
    let mut patch = serde_json::Map::new();
    if let Some(raw) = body.get("project_root") {
        let path = match raw {
            Value::Null => None,
            Value::String(s) if s.trim().is_empty() => None,
            Value::String(s) if Path::new(s).is_absolute() => {
                Some(nola_tools::canonicalize_clean(Path::new(s)).ok()
                    .filter(|p| p.is_dir()).ok_or((422, "workspace_unavailable"))?)
            }
            _ => return Err((422, "workspace_unavailable")),
        };
        patch.insert("project_root".into(), json!(path));
    }
    if let Some(v) = body.bool_any(&["enabled"]) { patch.insert("enabled".into(), json!(v)); }
    if let Some(backend) = body.str_any(&["backend_url"]).map(str::trim) {
        if !backend.is_empty() && !reqwest::Url::parse(backend).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.host().is_some()
                && url.username().is_empty() && url.password().is_none()
                && url.query().is_none() && url.fragment().is_none()
        }) { return Err((422, "invalid_url")); }
        patch.insert("backend_url".into(), json!(backend));
    }
    if let Some(v) = body.str_non_empty(&["execution_backend"]) { patch.insert("execution_backend".into(), json!(v)); }
    if let Some(v) = body.i64_any(&["turn_timeout_seconds"]) { patch.insert("turn_timeout_seconds".into(), json!(v.clamp(30, 14400))); }
    if let Some(v) = body.i64_any(&["poll_seconds", "poll_interval_secs"]) {
        let seconds = v.clamp(1, 300);
        patch.insert("poll_seconds".into(), json!(seconds));
        patch.insert("poll_interval_secs".into(), json!(seconds));
    }
    let clear = body.bool_any(&["clear_access_token"]).unwrap_or(false);
    let token = body.str_non_empty(&["access_token"]);
    if token.is_some_and(|s| clear || s.len() > 8192 || !s.bytes().all(|b| b.is_ascii_graphic())) {
        return Err((422, "invalid_token"));
    }
    let vault = (clear || token.is_some()).then(|| Vault::open(resolve_vault_path_for_store(store)))
        .transpose().map_err(|_| (500, "storage_error"))?;
    let result = update_messaging_worker(store, |fields| {
        let previous_backend = fields.get("backend_url").or_else(|| fields.get("url")).and_then(Value::as_str).unwrap_or("");
        if fields.get("has_access_token") == Some(&json!(true)) && vault.is_none()
            && patch.get("backend_url").is_some_and(|v| v != previous_backend.trim()) {
            return Err(nola_store::StoreError::Conflict("credential_target_changed".into()));
        }
        if let Some(vault) = vault {
            if let Some(token) = token { vault.set_secret("messaging_worker_access_token", token)?; }
            else { vault.delete_secret("messaging_worker_access_token")?; }
            fields.insert("has_access_token".into(), json!(token.is_some()));
            fields.remove("access_token");
        }
        fields.extend(patch);
        Ok(())
    });
    match result {
        Ok(value) => Ok(messaging_worker_snapshot(&value)),
        Err(nola_store::StoreError::Conflict(code)) if code == "credential_target_changed" => Err((409, "credential_target_changed")),
        Err(_) => Err((500, "storage_error")),
    }
}

pub(super) fn channel_vault_secret_key(conn_id: &str) -> String {
    format!(
        "{}{conn_id}",
        nola_modules::automations_messaging::CANONICAL_CHANNEL_SECRET_PREFIX
    )
}

pub(super) fn save_messaging_channels(
    store: &Store, rows: &[Value], must_exist: Option<bool>,
) -> Result<Vec<Value>, nola_store::StoreError> {
    use nola_store::StoreError;
    let vault = Vault::open_shared(&resolve_vault_path_for_store(store))?;
    store.with_write_tx(|tx| {
        let keys: std::collections::HashSet<_> = vault.list_keys()?.into_iter().collect();
        let mut seen = std::collections::HashSet::new();
        let mut saved = Vec::with_capacity(rows.len());
        let mut secrets = Vec::new();
        for raw in rows {
            if !raw.is_object() { return Err(StoreError::Conflict("invalid_argument".into())); }
            let id = raw.str_non_empty(&["connection_id", "id"]).map(str::to_owned).unwrap_or_else(new_id);
            if !seen.insert(id.clone()) { return Err(StoreError::Conflict("duplicate_channel".into())); }
            let current = tx.get_module_record::<Value>("messaging_channel", &id)?;
            if must_exist.is_some_and(|required| current.is_some() != required) {
                return Err(StoreError::Conflict("channel_changed".into()));
            }
            let secret = raw.str_non_empty(&["webhook_secret"]);
            let has_secret = secret.is_some() || nola_modules::automations_messaging::channel_secret_vault_keys(&id)
                .iter().any(|key| keys.contains(key));
            let mut item = normalize_messaging_channel(raw, &id, has_secret);
            if let Some(existing) = current {
                if let Some(received) = existing.get("last_received_at") {
                    item["last_received_at"] = received.clone();
                }
                if raw.get("endpoint").is_none() && item["endpoint"] == "" && existing["endpoint"].is_string() {
                    item["endpoint"] = existing["endpoint"].clone();
                }
            }
            tx.put_module_record("messaging_channel", &id, &item)?;
            if let Some(secret) = secret { secrets.push((channel_vault_secret_key(&id), secret)); }
            saved.push(item);
        }
        vault.set_secrets(secrets.iter().map(|(key, secret)| (key.as_str(), *secret)))?;
        Ok(saved)
    })
}

pub(super) fn resolve_channel_webhook_secret(store: &Store, channel: &Value) -> String {
    let conn_id = channel.str_any(&["connection_id", "id"])
        .map(str::trim)
        .unwrap_or("");
    if !conn_id.is_empty() {
        if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
            if let Some(sec) =
                nola_modules::automations_messaging::resolve_channel_secret_from_vault(
                    &vault, conn_id,
                )
            {
                return sec;
            }
        }
    }
    if let Some(s) = channel.str_non_empty(&["webhook_secret"])
    {
        return s.to_string();
    }
    if let Some(ref_name) = channel.str_non_empty(&["webhook_secret_ref"])
    {
        if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
            if let Ok(Some(sec)) = vault.get_secret(ref_name) {
                if !sec.trim().is_empty() {
                    return sec;
                }
            }
        }
        // SEC-7: Restrict `webhook_secret_ref` env var lookups to `NOLA_WEBHOOK_` prefix!
        if ref_name.starts_with("NOLA_WEBHOOK_") {
            if let Ok(env_val) = std::env::var(ref_name) {
                if !env_val.trim().is_empty() {
                    return env_val;
                }
            }
        }
    }
    std::env::var("NOLA_CHANNEL_WEBHOOK_SECRET").unwrap_or_default()
}
