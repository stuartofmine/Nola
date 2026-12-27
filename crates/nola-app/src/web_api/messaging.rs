// SPDX-License-Identifier: AGPL-3.0-only
//! Channel and worker projections shared by the Host settings and management APIs.

use nola_store::{Store, Vault};
use nola_types::now_ms;
use serde_json::{json, Value};
use crate::config::resolve_vault_path_for_store;
use crate::json_args::JsonValueExt;

pub(crate) fn list_messaging_channels(store: &Store) -> Result<Vec<Value>, nola_store::StoreError> {
    let items: Vec<Value> = store.list_module_records("messaging_channel")?;
    if items.is_empty() { return Ok(items); }
    // Listing channels needs the presence of credentials, never their plaintext.
    let keys: std::collections::HashSet<_> = Vault::open_shared(&resolve_vault_path_for_store(store))?
        .list_keys()?.into_iter().collect();
    Ok(items.into_iter().map(|row| {
        let id = row.str_any(&["connection_id", "id"]).unwrap_or("");
        let has_secret = nola_modules::automations_messaging::channel_secret_vault_keys(id)
            .iter().any(|key| keys.contains(key));
        normalize_messaging_channel(&row, id, has_secret)
    }).collect())
}

pub(crate) fn normalize_messaging_channel(raw: &Value, conn_id: &str, has_vault_secret: bool) -> Value {
    let kind = raw.str_or(&["kind"], "telegram");
    let display_name = raw.str_any(&["display_name", "name"])
        .unwrap_or(conn_id);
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

pub(crate) fn messaging_worker_settings(worker_saved: &Value) -> Value {
    json!({
        "enabled": worker_saved.bool_any(&["enabled"]).unwrap_or(false), "backend_url": worker_saved.str_or(&["backend_url", "url"], ""),
        "has_access_token": worker_saved.bool_any(&["has_access_token"]).unwrap_or(false),
        "execution_backend": worker_saved.str_or(&["execution_backend"], "nola"),
        "turn_timeout_seconds": worker_saved.i64_any(&["turn_timeout_seconds"]).unwrap_or(600).clamp(30, 14400),
        "poll_seconds": worker_saved.i64_any(&["poll_seconds", "poll_interval_secs"]).unwrap_or(5).clamp(1, 300),
        "project_root": worker_saved.str_any(&["project_root"]).filter(|s| !s.is_empty()).map(|s| json!(s)).unwrap_or(Value::Null)
    })
}
