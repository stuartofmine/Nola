// SPDX-License-Identifier: Apache-2.0
//! Sign in with ChatGPT (SIWC) OAuth bridge, callback listener, and snapshot helpers.

use crate::json_args::JsonValueExt;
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
    auth_code: Option<String>,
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
                Ok(code) => {
                    self.auth_code = Some(code);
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

const SIWC_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const SIWC_OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";

fn exchange_siwc_oauth_code(
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("siwc_token_client_error:{e}"))?;
    let resp = client
        .post(SIWC_OAUTH_TOKEN_URL)
        .header("Accept", "application/json")
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", SIWC_OAUTH_CLIENT_ID),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", code_verifier),
        ])
        .send()
        .map_err(|e| format!("siwc_token_exchange_network_error:{e}"))?;
    let status = resp.status();
    let body_text = resp.text().unwrap_or_default();
    if !status.is_success() {
        let snippet: String = body_text.trim().chars().take(200).collect();
        return Err(format!("siwc_token_exchange_http_{}:{snippet}", status.as_u16()));
    }
    serde_json::from_str::<Value>(&body_text)
        .map_err(|e| format!("siwc_token_exchange_invalid_json:{e}"))
}

fn refresh_siwc_oauth_token(refresh_token: &str) -> Result<Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("siwc_refresh_client_error:{e}"))?;
    let resp = client
        .post(SIWC_OAUTH_TOKEN_URL)
        .header("Accept", "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", SIWC_OAUTH_CLIENT_ID),
            ("refresh_token", refresh_token),
        ])
        .send()
        .map_err(|e| format!("siwc_refresh_network_error:{e}"))?;
    let status = resp.status();
    let body_text = resp.text().unwrap_or_default();
    if !status.is_success() {
        let snippet: String = body_text.trim().chars().take(200).collect();
        return Err(format!("siwc_refresh_http_{}:{snippet}", status.as_u16()));
    }
    serde_json::from_str::<Value>(&body_text)
        .map_err(|e| format!("siwc_refresh_invalid_json:{e}"))
}

fn jwt_is_expired_or_expiring(token: &str, leeway_secs: i64) -> bool {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let mut parts = token.trim().split('.');
    let (Some(_header), Some(payload_b64), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(payload_bytes) = URL_SAFE_NO_PAD.decode(payload_b64.trim_end_matches('=')) else {
        return false;
    };
    let Ok(claims) = serde_json::from_slice::<Value>(&payload_bytes) else {
        return false;
    };
    let Some(exp) = claims
        .get("exp")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
    else {
        return false;
    };
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    exp <= now_secs.saturating_add(leeway_secs)
}

/// Proactively ensure a SIWC (`siwc_responses`) OAuth access token is present and not
/// expired (within a 60s leeway). Returns `Some(fresh_token)` when a newer token was loaded
/// from Vault or refreshed via `refresh_siwc_oauth_token`, or `None` if `current_token` is
/// already fresh (or refresh could not be performed).
pub(crate) fn ensure_fresh_siwc_access_token(
    store: &Store,
    connection_id: &str,
    current_token: &str,
) -> Option<String> {
    const EXPIRY_LEEWAY_SECS: i64 = 60;
    let trimmed = current_token.trim();
    if !trimmed.is_empty() && !jwt_is_expired_or_expiring(trimmed, EXPIRY_LEEWAY_SECS) {
        return None;
    }

    static SIWC_REFRESH_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    let _guard = SIWC_REFRESH_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .ok();

    let vault = crate::config::open_vault_for_store(store).ok()?;
    let conn_id = connection_id.trim();
    let account_id = conn_id
        .strip_prefix("siwc-")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            store
                .get_kv("siwc_account")
                .ok()
                .flatten()
                .and_then(|v| {
                    v.str_any(&["account_id", "id"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
        });

    let conn_secret_key = (!conn_id.is_empty()).then(|| crate::config::vault_secret_key(conn_id));
    let mut candidate_keys: Vec<String> = Vec::with_capacity(3);
    if let Some(ref aid) = account_id {
        candidate_keys.push(format!("siwc_access_token:{aid}"));
    }
    candidate_keys.push("siwc_access_token".to_string());
    if let Some(ref ck) = conn_secret_key {
        candidate_keys.push(ck.clone());
    }
    for key in &candidate_keys {
        if let Ok(Some(cand)) = vault.get_secret(key) {
            let cand_trimmed = cand.trim();
            if !cand_trimmed.is_empty()
                && !jwt_is_expired_or_expiring(cand_trimmed, EXPIRY_LEEWAY_SECS)
            {
                if let Some(ref ck) = conn_secret_key {
                    if key != ck {
                        let _ = vault.set_secret(ck, cand_trimmed);
                    }
                }
                return Some(cand_trimmed.to_string());
            }
        }
    }

    let refresh_token = account_id
        .as_deref()
        .and_then(|aid| {
            vault
                .get_secret(&format!("siwc_refresh_token:{aid}"))
                .ok()
                .flatten()
        })
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            vault
                .get_secret("siwc_refresh_token")
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
        })?;

    let tok_json = refresh_siwc_oauth_token(refresh_token.trim()).ok()?;
    let new_access = tok_json
        .str_any(&["access_token"])
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let _ = vault.set_secret("siwc_access_token", &new_access);
    if let Some(ref aid) = account_id {
        let _ = vault.set_secret(&format!("siwc_access_token:{aid}"), &new_access);
    }
    if let Some(ref ck) = conn_secret_key {
        let _ = vault.set_secret(ck, &new_access);
    }
    if let Some(new_rt) = tok_json
        .str_any(&["refresh_token"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = vault.set_secret("siwc_refresh_token", new_rt);
        if let Some(ref aid) = account_id {
            let _ = vault.set_secret(&format!("siwc_refresh_token:{aid}"), new_rt);
        }
    }

    Some(new_access)
}

/// Resolve the Codex `client_version` query param, preferring local `~/.codex/models_cache.json`
/// if present, otherwise falling back to a current Codex CLI version so OpenAI returns the
/// full modern model catalog (e.g. GPT-6.2/6.1) instead of legacy-only entries.
fn siwc_codex_client_version() -> String {
    if let Some(home) = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|p| std::path::PathBuf::from(p).join(".codex"))
        })
    {
        if let Ok(bytes) = std::fs::read(home.join("models_cache.json")) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(cv) = v.str_any(&["client_version"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return cv.to_string();
                }
            }
        }
    }
    "0.174.0".to_string()
}

/// Live-discover models available to the signed-in ChatGPT subscription via the
/// official Codex OAuth endpoint (`chatgpt.com/backend-api/codex/models`).
pub(crate) fn fetch_siwc_live_models(access_token: &str) -> Option<Vec<Value>> {
    let token = access_token.trim();
    if token.is_empty() {
        return None;
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .ok()?;
    let client_version = siwc_codex_client_version();
    let url = format!("https://chatgpt.com/backend-api/codex/models?client_version={client_version}");
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("originator", "codex_cli_rs")
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().ok()?;
    let raw_list = body.arr_any(&["models", "data"])?;
    let has_listed = raw_list
        .iter()
        .any(|item| item.str_any(&["visibility"]) == Some("list"));
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in raw_list {
        if has_listed && item.str_any(&["visibility"]) == Some("hide") {
            continue;
        }
        let model_id = item.str_any(&["slug", "id", "model_id"])
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(model_id) = model_id else { continue };
        if !seen.insert(model_id.to_string()) {
            continue;
        }
        let display_name = item.str_any(&["display_name", "title", "name"])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_id);
        let context_window = item.u64_any(&["context_window", "context_length"])
            .unwrap_or(272_000);
        let output_limit = item.u64_any(&["max_output_tokens", "output_limit"])
            .unwrap_or(32_768);
        let modalities: Vec<Value> = item.arr_any(&["input_modalities", "modalities"])
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| json!(s))
                    .collect()
            })
            .filter(|v: &Vec<Value>| !v.is_empty())
            .unwrap_or_else(|| vec![json!("text"), json!("image")]);
        let raw_reasoning_levels = item.arr_any(&["supported_reasoning_levels", "reasoning_levels"]);
        let reasoning_levels: Vec<Value> = match raw_reasoning_levels {
            Some(arr) => arr
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.str_any(&["effort"]))
                        .map(|s| json!(s))
                })
                .collect(),
            None => {
                if item.bool_any(&["reasoning", "thinking"])
                    == Some(false)
                {
                    Vec::new()
                } else {
                    vec![json!("low"), json!("medium"), json!("high")]
                }
            }
        };
        let reasoning_supported = !reasoning_levels.is_empty();
        out.push(json!({
            "model_id": model_id,
            "display_name": display_name,
            "protocol": "siwc_responses",
            "context_window": context_window,
            "output_limit": output_limit,
            "modalities": modalities,
            "reasoning_levels": reasoning_levels,
            "summary_supported": reasoning_supported,
            "execution_capabilities": {
                "toolCalls": true,
                "imageInput": modalities.iter().any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("image"))),
                "reasoning": reasoning_supported,
                "samplingParameters": false
            }
        }));
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Sync the SIWC connection and discovered models into `applied_config` so users can
/// start chatting immediately without manually running `nola config edit`.
fn sync_siwc_into_applied_config(store: &Store, account_id: &str, conn_snap: &Value, token: Option<&str>) {
    let conn_id = format!("siwc-{account_id}");
    let models_arr = conn_snap
        .pointer("/document/catalog/models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if models_arr.is_empty() {
        return;
    }
    let mut cfg = load_active_config(store);
    let entries: Vec<crate::config::ModelEntry> = models_arr
        .iter()
        .filter_map(|m| {
            let id = m.get("model_id")?.as_str()?.trim();
            if id.is_empty() {
                return None;
            }
            let reasoning_levels: Vec<String> = m.arr_any(&["reasoning_levels"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let reasoning = m
                .pointer("/execution_capabilities/reasoning")
                .and_then(Value::as_bool)
                .unwrap_or(!reasoning_levels.is_empty());
            let image_input = m
                .pointer("/execution_capabilities/imageInput")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    m.arr_any(&["modalities"])
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .any(|s| s.eq_ignore_ascii_case("image"))
                        })
                        .unwrap_or(true)
                });
            let summary_supported = m.bool_any(&["summary_supported"])
                .unwrap_or(reasoning);
            Some(crate::config::ModelEntry {
                id: id.to_string(),
                context_window: m.u64_any(&["context_window"]).map(|v| v as usize),
                max_output_tokens: m.u64_any(&["output_limit"]).map(|v| v as usize),
                capabilities: Some(nola_types::ModelCapabilities {
                    image_input,
                    reasoning,
                    stream_reasoning: reasoning,
                    supported_reasoning_levels: reasoning_levels,
                    supports_reasoning_summary: summary_supported,
                    ..Default::default()
                }),
                ..Default::default()
            })
        })
        .collect();
    let Some(first_model) = entries.first().map(|e| e.id.clone()) else {
        return;
    };
    let new_conn = crate::config::ConnectionConfig {
        id: conn_id.clone(),
        endpoint: "https://chatgpt.com/backend-api/codex".to_string(),
        protocol: Some("siwc_responses".to_string()),
        provider: Some("openai".to_string()),
        api_key: token.map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string),
        api_key_env: None,
        headers: Default::default(),
        models: entries,
    };
    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
        *existing = new_conn;
    } else {
        cfg.llm.connections.push(new_conn);
    }
    if cfg.llm.default_model.is_none() {
        cfg.llm.default_model = Some(crate::config::DefaultModelSelection {
            connection: conn_id.clone(),
            model: first_model,
        });
    }
    let _ = crate::config::save_applied_config(store, &cfg);
}

pub(crate) fn siwc_default_connection_snapshot(account_id: &str, revision: i64) -> Value {
    let conn_id = format!("siwc-{account_id}");
    json!({
        "revision": revision,
        "document": {
            "format_version": 1,
            "connection": {
                "id": conn_id,
                "display_name": "ChatGPT",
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
                        "model_id": "gpt-6.2-sol",
                        "display_name": "GPT-6.2 Sol",
                        "protocol": "siwc_responses",
                        "context_window": 1050000,
                        "output_limit": 128000,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high", "xhigh"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    },
                    {
                        "model_id": "gpt-6.2-astra",
                        "display_name": "GPT-6.2 Astra",
                        "protocol": "siwc_responses",
                        "context_window": 1050000,
                        "output_limit": 128000,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high", "xhigh"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    },
                    {
                        "model_id": "gpt-6.1-sol",
                        "display_name": "GPT-6.1 Sol",
                        "protocol": "siwc_responses",
                        "context_window": 1050000,
                        "output_limit": 128000,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high", "xhigh"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    },
                    {
                        "model_id": "gpt-6.1-terra",
                        "display_name": "GPT-6.1 Terra",
                        "protocol": "siwc_responses",
                        "context_window": 1050000,
                        "output_limit": 128000,
                        "modalities": ["text", "image"],
                        "reasoning_levels": ["low", "medium", "high"],
                        "summary_supported": true,
                        "execution_capabilities": Value::Null
                    },
                    {
                        "model_id": "gpt-6-luna",
                        "display_name": "GPT-6 Luna",
                        "protocol": "siwc_responses",
                        "context_window": 400000,
                        "output_limit": 128000,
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

/// Token-free connection snapshot built from an active `chatgpt_plan` side-vault account
/// so `model_siwc` model discovery can surface ChatGPT models without copying or exposing tokens.
pub(crate) fn bridged_chatgpt_plan_connection_snapshot(
    plan: &crate::model_control::chatgpt_plan::BridgedPlanAccountSummary,
    revision: i64,
) -> Value {
    let models: Vec<Value> = if plan.models.is_empty() {
        siwc_default_connection_snapshot(&plan.account_id, revision)
            .pointer("/document/catalog/models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    } else {
        plan.models
            .iter()
            .map(|(slug, display_name)| {
                let context_window = crate::model_catalog::resolve_model_context_window(
                    None,
                    crate::model_control::chatgpt_plan::RESOURCE,
                    slug,
                    false,
                );
                json!({
                    "model_id": slug,
                    "display_name": display_name,
                    "protocol": "responses",
                    "context_window": context_window,
                    "output_limit": 32_768,
                    "modalities": ["text", "image"],
                    "reasoning_levels": ["low", "medium", "high"],
                    "summary_supported": true,
                    "execution_capabilities": Value::Null
                })
            })
            .collect()
    };
    json!({
        "revision": revision,
        "document": {
            "format_version": 1,
            "connection": {
                "id": plan.account_id,
                "display_name": "ChatGPT",
                "base_url": crate::model_control::chatgpt_plan::RESOURCE,
                "protocols": ["responses"],
                "account_id": plan.account_id,
                "source": "chatgpt_plan",
                "source_id": plan.account_id,
                "enabled": true
            },
            "catalog": {
                "observed_at_ms": now_ms(),
                "source": "chatgpt_plan",
                "models": models
            },
            "capability_assessments": []
        }
    })
}

/// Token-free status query for `nola model-siwc-bridge status`, reading through to an active
/// `chatgpt_plan` side-vault account when no `siwc_account` / `siwc_access_token` is present.
pub(crate) fn query_siwc_status(store: &Store, vault: &Vault) -> Value {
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
    if !has_token && account.is_none() {
        if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
            let bridged = json!({
                "account_id": plan.account_id,
                "email": plan.label,
                "display_name": plan.label,
                "source": "chatgpt_plan",
                "revision": 1,
                "session_revision": 1,
                "authenticated": true
            });
            return json!({
                "ok": true,
                "status": "connected",
                "authenticated": true,
                "account": bridged.clone(),
                "accounts": [bridged]
            });
        }
    }
    let accounts: Vec<Value> = account.iter().cloned().collect();
    json!({
        "ok": true,
        "status": if has_token { "connected" } else { "disconnected" },
        "authenticated": has_token,
        "account": account,
        "accounts": accounts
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
                        v.str_any(&["account_id", "id"])
                    })
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let email = req
                    .and_then(|v| {
                        v.str_any(&["email", "label", "display_name"])
                    })
                    .unwrap_or("")
                    .to_string();
                if let Some(tok) = req
                    .and_then(|v| {
                        v.str_any(&["access_token", "token"])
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
                    .and_then(|v| v.str_any(&["account_id"]))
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
            _ => Ok(query_siwc_status(store, &vault)),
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

        let request_id = frame.str_any(&["request_id"])
            .map(ToString::to_string);
        let raw_type = frame.str_any(&["type", "operation", "action"])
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
            req.str_any(&["action"])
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
                let account_id = req.str_any(&["account_id"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let expected_rev = req.i64_any(&["expected_account_revision"]);
                let display_name = req.str_any(&["display_name"])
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
                    "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_EMoamEEZ73f0CkXaXp7hrann&redirect_uri={encoded_redirect}&scope=openid+profile+email+offline_access&code_challenge={challenge}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=codex_cli_rs&state={state}"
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
                    auth_code: None,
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
                    let mut exchanged_token: Option<String> = None;
                    if let Some(code) = flow.auth_code.clone().filter(|s| !s.trim().is_empty()) {
                        match exchange_siwc_oauth_code(&code, &flow.redirect_uri, &flow.pkce_verifier) {
                            Ok(tok_json) => {
                                if let Some(access) = tok_json.str_any(&["access_token"])
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    let _ = vault.set_secret(
                                        &format!("siwc_access_token:{}", flow.account_id),
                                        access,
                                    );
                                    let _ = vault.set_secret("siwc_access_token", access);
                                    exchanged_token = Some(access.to_string());
                                }
                                if let Some(refresh) = tok_json.str_any(&["refresh_token"])
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    let _ = vault.set_secret(
                                        &format!("siwc_refresh_token:{}", flow.account_id),
                                        refresh,
                                    );
                                    let _ = vault.set_secret("siwc_refresh_token", refresh);
                                }
                                if exchanged_token.is_none() {
                                    flow.phase = "failed".into();
                                    flow.error = Some("siwc_token_exchange_missing_access_token".into());
                                    flow.authorization_url = None;
                                    let flow_val = flow.to_json();
                                    emit_compact_json_line(&json!({
                                        "type": "flow",
                                        "request_id": request_id,
                                        "flow": flow_val
                                    }));
                                    continue;
                                }
                            }
                            Err(err) => {
                                flow.phase = "failed".into();
                                flow.error = Some(err);
                                flow.authorization_url = None;
                                let flow_val = flow.to_json();
                                emit_compact_json_line(&json!({
                                    "type": "flow",
                                    "request_id": request_id,
                                    "flow": flow_val
                                }));
                                continue;
                            }
                        }
                    }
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
                    if let Some(ref tok) = exchanged_token {
                        let mut conn_snap = siwc_default_connection_snapshot(&flow.account_id, next_rev);
                        if let Some(live_models) = fetch_siwc_live_models(tok) {
                            if let Some(cat) = conn_snap
                                .pointer_mut("/document/catalog")
                                .and_then(Value::as_object_mut)
                            {
                                cat.insert("models".into(), Value::Array(live_models));
                                cat.insert("source".into(), json!("nola_chatgpt_live"));
                            }
                        }
                        let _ = store.set_kv(&format!("siwc_connection:{}", flow.account_id), &conn_snap);
                        upsert_siwc_model_connection_record(store, &conn_snap);
                        sync_siwc_into_applied_config(store, &flow.account_id, &conn_snap, Some(tok.as_str()));
                    }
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
                let account_id = req.str_any(&["account_id"])
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("siwc-default")
                    .to_string();
                let expected_rev = req.i64_any(&["expected_account_revision"])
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
                    .and_then(|m| m.i64_any(&["revision"]))
                    .unwrap_or(expected_rev)
                    .max(expected_rev);
                let mut session_rev = stored_meta
                    .as_ref()
                    .and_then(|m| m.i64_any(&["session_revision"]))
                    .unwrap_or(1);
                let display_name = stored_meta
                    .as_ref()
                    .and_then(|m| {
                        m.str_any(&["display_name", "email"])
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
                        .and_then(|m| m.bool_any(&["authenticated"]))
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
                            let c_rev = existing_conn.i64_any(&["revision"])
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
                        let mut refreshed_ok = has_token;
                        if let Some(rt) = vault
                            .get_secret(&format!("siwc_refresh_token:{account_id}"))
                            .ok()
                            .flatten()
                            .or_else(|| vault.get_secret("siwc_refresh_token").ok().flatten())
                            .filter(|s| !s.trim().is_empty())
                        {
                            if let Ok(tok_json) = refresh_siwc_oauth_token(&rt) {
                                if let Some(access) = tok_json.str_any(&["access_token"])
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    let _ = vault.set_secret(
                                        &format!("siwc_access_token:{account_id}"),
                                        access,
                                    );
                                    let _ = vault.set_secret("siwc_access_token", access);
                                    let _ = vault.set_secret(
                                        &crate::config::vault_secret_key(&format!("siwc-{account_id}")),
                                        access,
                                    );
                                    refreshed_ok = true;
                                }
                                if let Some(new_rt) = tok_json.str_any(&["refresh_token"])
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    let _ = vault.set_secret(
                                        &format!("siwc_refresh_token:{account_id}"),
                                        new_rt,
                                    );
                                    let _ = vault.set_secret("siwc_refresh_token", new_rt);
                                }
                            }
                        }
                        session_rev += 1;
                        let meta = json!({
                            "account_id": account_id,
                            "display_name": display_name,
                            "revision": stored_rev,
                            "session_revision": session_rev,
                            "authenticated": refreshed_ok,
                            "updated_at_ms": now_ms()
                        });
                        let _ = store.set_kv(&format!("siwc_account:{account_id}"), &meta);
                        json!({
                            "type": "account",
                            "request_id": request_id,
                            "result": {
                                "owner_id": owner_id,
                                "account_id": account_id,
                                "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, refreshed_ok),
                                "session": {
                                    "account_id": account_id,
                                    "session_revision": session_rev,
                                    "signed_in": refreshed_ok,
                                    "plan_usage_authorized": refreshed_ok,
                                    "reauthorization_required": !refreshed_ok,
                                    "revocation_unconfirmed": false
                                },
                                "connection": Value::Null,
                                "inference_performed": false
                            }
                        })
                    }
                    "models" | "discovermodels" => {
                        if !has_token && stored_meta.is_none() {
                            if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
                                let conn_snap = bridged_chatgpt_plan_connection_snapshot(&plan, stored_rev);
                                json!({
                                    "type": "account",
                                    "request_id": request_id,
                                    "result": {
                                        "owner_id": owner_id,
                                        "account_id": plan.account_id,
                                        "account": siwc_account_snapshot(&plan.account_id, &plan.label, stored_rev, true),
                                        "session": {
                                            "account_id": plan.account_id,
                                            "session_revision": session_rev,
                                            "signed_in": true,
                                            "plan_usage_authorized": true,
                                            "reauthorization_required": false,
                                            "revocation_unconfirmed": false
                                        },
                                        "connection": conn_snap,
                                        "inference_performed": false
                                    }
                                })
                            } else {
                                let conn_snap = siwc_default_connection_snapshot(&account_id, stored_rev);
                                json!({
                                    "type": "account",
                                    "request_id": request_id,
                                    "result": {
                                        "owner_id": owner_id,
                                        "account_id": account_id,
                                        "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, false),
                                        "session": {
                                            "account_id": account_id,
                                            "session_revision": session_rev,
                                            "signed_in": false,
                                            "plan_usage_authorized": false,
                                            "reauthorization_required": true,
                                            "revocation_unconfirmed": false
                                        },
                                        "connection": conn_snap,
                                        "inference_performed": false
                                    }
                                })
                            }
                        } else {
                            let token_str = vault
                                .get_secret(&format!("siwc_access_token:{account_id}"))
                                .ok()
                                .flatten()
                                .or_else(|| vault.get_secret("siwc_access_token").ok().flatten());
                            let mut conn_snap = siwc_default_connection_snapshot(&account_id, stored_rev);
                            if let Some(live_models) = token_str
                                .as_deref()
                                .and_then(fetch_siwc_live_models)
                            {
                                if let Some(cat) = conn_snap
                                    .pointer_mut("/document/catalog")
                                    .and_then(Value::as_object_mut)
                                {
                                    cat.insert("models".into(), Value::Array(live_models));
                                    cat.insert("source".into(), json!("nola_chatgpt_live"));
                                }
                            }
                            let _ = store.set_kv(&format!("siwc_connection:{account_id}"), &conn_snap);
                            upsert_siwc_model_account_record(
                                store,
                                &account_id,
                                &display_name,
                                stored_rev,
                                has_token,
                            );
                            upsert_siwc_model_connection_record(store, &conn_snap);
                            sync_siwc_into_applied_config(store, &account_id, &conn_snap, token_str.as_deref());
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
                    }
                    _ => {
                        // account_status
                        if !has_token && stored_meta.is_none() {
                            if let Some(plan) = crate::model_control::chatgpt_plan::read_bridged_account_summary(store) {
                                json!({
                                    "type": "account",
                                    "request_id": request_id,
                                    "result": {
                                        "owner_id": owner_id,
                                        "account_id": plan.account_id,
                                        "account": siwc_account_snapshot(&plan.account_id, &plan.label, stored_rev, true),
                                        "session": {
                                            "account_id": plan.account_id,
                                            "session_revision": session_rev,
                                            "signed_in": true,
                                            "plan_usage_authorized": true,
                                            "reauthorization_required": false,
                                            "revocation_unconfirmed": false
                                        },
                                        "connection": Value::Null,
                                        "inference_performed": false
                                    }
                                })
                            } else {
                                json!({
                                    "type": "account",
                                    "request_id": request_id,
                                    "result": {
                                        "owner_id": owner_id,
                                        "account_id": account_id,
                                        "account": siwc_account_snapshot(&account_id, &display_name, stored_rev, false),
                                        "session": {
                                            "account_id": account_id,
                                            "session_revision": session_rev,
                                            "signed_in": false,
                                            "plan_usage_authorized": false,
                                            "reauthorization_required": true,
                                            "revocation_unconfirmed": false
                                        },
                                        "connection": Value::Null,
                                        "inference_performed": false
                                    }
                                })
                            }
                        } else {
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
    let Some(conn_id) = conn.str_any(&["id"]) else {
        return;
    };
    let rev = conn_snap.i64_any(&["revision"])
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
