// SPDX-License-Identifier: Apache-2.0
//! Messaging channel gateway routing, worker reconciliation, and webhook secret normalization.

use crate::json_args::JsonValueExt;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use nola_llm::is_loopback_url;
use nola_modules::automations_messaging::spawn_messaging_channel_worker_with_tools;
use nola_modules::ModulesSuite;
use nola_store::{Store, Vault};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::config::{
    load_active_config, resolve_model_route, resolve_requested_model_selection,
    resolve_vault_path_for_store, DefaultModelSelection,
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
    let snap = load_messaging_worker_snapshot(store);
    let explicitly_enabled = snap.bool_any(&["enabled"]).unwrap_or(false);
    let has_native_im = has_enabled_native_im_channel(store);
    let should_run = explicitly_enabled || has_native_im;

    if has_native_im && !explicitly_enabled {
        let mut updated = snap;
        if let Some(obj) = updated.as_object_mut() {
            obj.insert("enabled".into(), json!(true));
        }
        let _ = store.set_kv("messaging_channel_worker", &updated);
    }

    let mut guard = worker_slot.lock().unwrap_or_else(|e| e.into_inner());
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
                registry.register(Arc::new(crate::image_gen_tool::ImageGenerationTool::new(
                    Arc::new(st.clone()),
                )));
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

    let mut cfg = load_active_config(store);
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

    // Resolve requested `body["model"]` against `cfg.llm.connections` (and `web_model_profiles`)!
    let mut forward_body = raw_body.to_vec();
    if let Ok(mut parsed_body) = serde_json::from_slice::<Value>(raw_body) {
        if let Some(req_model) = parsed_body.str_non_empty(&["model"])
            .map(ToString::to_string)
        {
            if let Some((conn_id, model_id)) =
                resolve_requested_model_selection(store, &cfg, &req_model)
            {
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: conn_id,
                    model: model_id.clone(),
                });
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

    let mut route = match resolve_model_route(&cfg) {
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
    crate::config::ensure_fresh_route_credentials(store, &mut route);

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
            // Stream live SSE responses chunk-by-chunk instead of buffering 16 MiB!
            if ct.to_ascii_lowercase().starts_with("text/event-stream") {
                let (tx, rx) = mpsc::channel::<Vec<u8>>();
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

pub(super) fn load_messaging_worker_snapshot(store: &Store) -> Value {
    let saved = store
        .get_kv("messaging_channel_worker")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    let poll_secs = saved.i64_any(&["poll_seconds", "poll_interval_secs"])
        .unwrap_or(5)
        .clamp(1, 300);
    let mut out = json!({
        "enabled": saved.bool_any(&["enabled"]).unwrap_or(false),
        "backend_url": saved.str_or(&["backend_url", "url"], ""),
        "has_access_token": saved.bool_any(&["has_access_token"]).unwrap_or(false),
        "execution_backend": saved.str_or(&["execution_backend"], "nola"),
        "turn_timeout_seconds": saved.i64_any(&["turn_timeout_seconds"]).unwrap_or(600).clamp(30, 14400),
        "poll_seconds": poll_secs,
        "poll_interval_secs": poll_secs,
        "project_root": saved.str_any(&["project_root"]).filter(|s| !s.is_empty()).map(|s| json!(s)).unwrap_or(Value::Null)
    });
    if let Some(dst) = out.as_object_mut() {
        for key in [
            "heartbeat_at_ms",
            "polls",
            "messages_processed",
            "outbound_sent",
            "last_error",
        ] {
            if let Some(val) = saved.get(key) {
                dst.insert(key.into(), val.clone());
            }
        }
    }
    out
}

pub(super) fn channel_vault_secret_key(conn_id: &str) -> String {
    format!(
        "{}{conn_id}",
        nola_modules::automations_messaging::CANONICAL_CHANNEL_SECRET_PREFIX
    )
}

pub(super) fn persist_channel_secret_and_normalize(store: &Store, raw: &Value) -> Value {
    let conn_id = raw.str_any(&["connection_id", "id"])
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    if let Some(secret) = raw.str_non_empty(&["webhook_secret"])
    {
        if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
            let _ = vault.set_secret(&channel_vault_secret_key(&conn_id), secret);
        }
    }
    let mut cleaned = raw.clone();
    if let Some(obj) = cleaned.as_object_mut() {
        obj.insert("connection_id".into(), json!(conn_id));
        obj.remove("webhook_secret");
    }
    normalize_messaging_channel(store, &cleaned)
}

pub(super) fn normalize_messaging_channel(store: &Store, raw: &Value) -> Value {
    let conn_id = raw.str_any(&["connection_id", "id"])
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let kind = raw.str_or(&["kind"], "telegram");
    let display_name = raw.str_any(&["display_name", "name"])
        .unwrap_or(&conn_id);
    let account_id = raw.str_or(&["account_id"], "");
    let credential_ref = raw.str_or(&["credential_ref"], "");
    let webhook_secret_ref = raw.str_or(&["webhook_secret_ref"], "");
    let verify_token_ref = raw.str_or(&["verify_token_ref"], "");
    let provider_config = raw
        .get("provider_config")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let enabled = raw.bool_any(&["enabled"])
        .unwrap_or(false);
    let state = raw.str_any(&["state"])
        .unwrap_or(if enabled { "ready" } else { "disabled" });
    let has_vault_secret = Vault::open(resolve_vault_path_for_store(store))
        .ok()
        .and_then(|v| {
            nola_modules::automations_messaging::resolve_channel_secret_from_vault(&v, &conn_id)
        })
        .is_some();
    let has_legacy_secret = raw.str_any(&["webhook_secret"])
        .is_some_and(|s| !s.trim().is_empty());
    let has_webhook_secret = has_vault_secret || has_legacy_secret;

    let endpoint = raw
        .get("endpoint")
        .or_else(|| provider_config.get("endpoint"))
        .or_else(|| provider_config.get("webhook_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let updated_at_ms = raw.i64_any(&["updated_at_ms"])
        .unwrap_or_else(now_ms);

    let mut out = json!({
        "id": conn_id,
        "connection_id": conn_id,
        "kind": kind,
        "name": display_name,
        "display_name": display_name,
        "endpoint": endpoint,
        "account_id": account_id,
        "credential_ref": credential_ref,
        "webhook_secret_ref": webhook_secret_ref,
        "verify_token_ref": verify_token_ref,
        "provider_config": provider_config,
        "enabled": enabled,
        "state": state,
        "has_webhook_secret": has_webhook_secret,
        "updated_at_ms": updated_at_ms
    });
    if let Some(last_rx) = raw.str_any(&["last_received_at"]) {
        out["last_received_at"] = json!(last_rx);
    }
    // SEC-7: NEVER expose plaintext `webhook_secret` in API responses!
    out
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
