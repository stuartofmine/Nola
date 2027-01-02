// SPDX-License-Identifier: AGPL-3.0-only
//! Shared bounded catalog discovery for saved model endpoints.
use crate::config::{resolve_connection_api_key, ConnectionConfig, ModelEntry};
use crate::json_args::JsonValueExt;
use crate::model_catalog::{
    enrich_catalog_with_known_metadata, ingest_catalog, parse_provider_models_catalog,
};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;
use url::Url;

use super::endpoint::{http_client, is_local_or_lan_url, Scope};

fn request(
    endpoint: &str,
    protocol: nola_types::ModelProtocol,
    key: &str,
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<(String, reqwest::blocking::Client, reqwest::blocking::RequestBuilder), String> {
    let base = endpoint.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("endpoint URL is empty".to_string());
    }
    let is_anthropic = protocol == nola_types::ModelProtocol::AnthropicMessages;
    let is_gemini = protocol == nola_types::ModelProtocol::Gemini;

    // A saved connection can point to the inference route itself.
    let mut parsed = crate::model_catalog::remote_endpoint_url(base)
        .ok_or_else(|| "invalid remote endpoint URL".to_string())?;
    let path = parsed.path().trim_end_matches('/');
    let base = if is_gemini && (path.contains(":generateContent") || path.contains(":streamGenerateContent")) {
        path.split_once("/models/")
            .map(|(prefix, _)| prefix)
            .unwrap_or(path)
    } else {
        ["/chat/completions", "/responses", "/messages"]
            .iter()
            .find_map(|suffix| path.strip_suffix(*suffix))
            .unwrap_or(path)
    };
    if !base.ends_with("/models") {
        let version = if is_anthropic && !base.ends_with("/v1") && !base.contains("/v1/") {
            "/v1"
        } else if is_gemini && !base.ends_with("/v1beta") && !base.ends_with("/v1") {
            "/v1beta"
        } else if !is_anthropic && !is_gemini && base.is_empty() {
            "/v1"
        } else {
            ""
        };
        parsed.set_path(&format!("{base}{version}/models"));
    } else {
        parsed.set_path(&base.to_owned());
    }
    if is_gemini {
        parsed.set_query(Some("pageSize=1000"));
    } else if is_anthropic {
        parsed.set_query(Some("limit=1000"));
    }
    let url = parsed.to_string();
    let client = catalog_client(&url)?;
    let mut rb = client.get(&url);
    let has_custom_auth = headers.keys().any(|k| {
        matches!(
            k.trim().to_ascii_lowercase().as_str(),
            "authorization" | "x-api-key" | "x-goog-api-key"
        )
    });
    if !key.is_empty() && !has_custom_auth {
        if is_anthropic {
            rb = rb
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        } else if is_gemini {
            rb = rb.header("x-goog-api-key", key);
        } else {
            rb = rb.bearer_auth(key);
        }
    } else if is_anthropic {
        rb = rb.header("anthropic-version", "2023-06-01");
    }
    for (k, v) in headers {
        let key_trim = k.trim();
        let val_trim = v.trim();
        if !key_trim.is_empty()
            && !val_trim.is_empty()
            && !key_trim.contains('\r')
            && !key_trim.contains('\n')
            && !val_trim.contains('\r')
            && !val_trim.contains('\n')
        {
            rb = rb.header(key_trim, val_trim);
        }
    }

    Ok((url, client, rb))
}

pub(crate) fn connection_request(
    conn: &ConnectionConfig,
) -> Result<(String, reqwest::blocking::RequestBuilder), String> {
    request(
        &conn.endpoint,
        conn.model_protocol(),
        &resolve_connection_api_key(conn).unwrap_or_default(),
        &conn.headers,
    ).map(|(url, _, request)| (url, request))
}

pub(crate) fn fetch_with_headers(
    endpoint: &str,
    protocol: &str,
    key: &str,
    headers: &std::collections::BTreeMap<String, String>,
    refresh: bool,
) -> Result<(String, Vec<Value>), String> {
    const MAX: u64 = 8 * 1024 * 1024;
    let endpoint = endpoint.trim().trim_end_matches('/');
    let (url, client, req) = request(
        endpoint,
        crate::model_catalog::model_protocol(protocol),
        key,
        headers,
    )?;
    crate::model_catalog::ensure_metadata_cache_loaded(refresh);
    let response = req
        .send()
        .map_err(|err| format!("model catalog request failed: {err}"))?;
    let status = response.status();
    let mut bytes = Vec::new();
    response
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > MAX {
        return Err("model catalog response exceeded 8 MiB".into());
    }
    if !status.is_success() {
        let msg = nola_llm::extract_provider_error_message(&String::from_utf8_lossy(&bytes));
        return Err(format!("HTTP {}: {}", status.as_u16(), msg));
    }
    let mut rows = parse_provider_models_catalog(&bytes, protocol)?;
    let mut seen = std::collections::HashSet::new();
    rows.retain(|row| {
        row.str_non_empty(&["model_id"])
            .is_some_and(|id| seen.insert(id.to_owned()))
    });
    if !rows.is_empty()
        && is_local_or_lan_url(&url)
        && !matches!(
            crate::model_catalog::model_protocol(protocol),
            nola_types::ModelProtocol::AnthropicMessages | nola_types::ModelProtocol::Gemini
        )
    {
        if let Some(bytes) = local_props(&client, &url, key) {
            crate::model_catalog::enrich_catalog_with_props(&mut rows, &bytes);
        }
    }
    ingest_catalog(endpoint, &rows);
    enrich_catalog_with_known_metadata(&mut rows, endpoint, refresh);
    Ok((url, rows))
}

pub(crate) fn discover(
    conn: &ConnectionConfig,
    refresh: bool,
) -> Result<(String, Vec<Value>), String> {
    fetch_with_headers(
        &conn.endpoint,
        conn.model_protocol().as_str(),
        &resolve_connection_api_key(conn).unwrap_or_default(),
        &conn.headers,
        refresh,
    )
}

/// What the provider offers belongs to the connection, so that every client shows the same
/// list. A model that was not there before stays off until a person turns it on.
pub(crate) fn keep(store: &nola_store::Store, id: &str, rows: &[Value]) -> Result<usize, (&'static str, String)> {
    if rows.is_empty() { return Ok(0); }
    let known = || -> std::collections::HashSet<String> {
        let current = crate::web_api::build_model_profiles_response(store);
        current["profiles"].as_array().into_iter().flatten().filter(|row| row["endpoint"]["id"] == id)
            .filter_map(|row| row["modelName"].as_str().map(str::to_owned)).collect()
    };
    let before = known();
    super::availability::again(|| super::connections::refresh(store, &json!({"connection_id": id, "models": rows}), &Value::Null).map(drop))?;
    crate::web_api::sync_web_model_profiles_cache(store);
    crate::web_api::invalidate_read_caches(store.instance_id());
    Ok(known().difference(&before).count())
}

/// Only the catalog changes. Never persist the runtime's hydrated credentials or
/// overwrite edits made while the provider was responding.
pub(crate) fn save_discovered(store: &nola_store::Store, original: &ConnectionConfig, rows: &[Value]) -> Result<(), String> {
    use crate::config::{load_active_config, open_vault_for_store, prepare_config_with_vault, validate_config, KV_APPLIED_CONFIG};
    use super::connections::{config_connection_to_canonical_record, write_record};
    if rows.is_empty() { return Ok(()); }
    let before = store.get_kv(KV_APPLIED_CONFIG).map_err(|e| e.to_string())?;
    let key = super::edit::credential_key(&original.id);
    let credential = store.get_kv(&key).map_err(|e| e.to_string())?;
    let mut cfg = load_active_config(store);
    let index = cfg.llm.connections.iter().position(|c| c.id == original.id).ok_or("revision_conflict")?;
    let conn = cfg.llm.connections.get_mut(index)
        .filter(|c| c.endpoint == original.endpoint && c.model_protocol() == original.model_protocol()
            && resolve_connection_api_key(c) == resolve_connection_api_key(original))
        .ok_or("revision_conflict")?;
    let profiles = store.get_kv("web_model_profiles").map_err(|e| e.to_string())?;
    let mut excluded = std::collections::HashSet::new();
    for p in profiles.as_ref().and_then(Value::as_array).into_iter().flatten().filter(|p| p["endpoint"]["id"] == original.id) {
        if p["endpoint"]["enabled"] == false { return Ok(()); }
        if !super::remote::active_chat_profile(p) {
            if let Some(id) = p.str_non_empty(&["modelName"]) { excluded.insert(id); }
        }
    }
    merge(conn, rows, &excluded);
    let conn = &cfg.llm.connections[index];
    let next = match before.as_ref() {
        Some(raw) => {
            validate_config(&cfg)?;
            let mut next = raw.clone();
            let saved = next.pointer_mut("/llm/connections").and_then(Value::as_array_mut)
                .and_then(|items| items.iter_mut().find(|c| c["id"] == original.id)).ok_or("revision_conflict")?;
            // Preserve extra per-model settings that are not fields of ModelEntry.
            let mut models = saved.get_mut("models").and_then(Value::as_array_mut)
                .map(std::mem::take).unwrap_or_default();
            for (index, model) in conn.models.iter().enumerate() {
                if let Some(row) = models.get_mut(index) {
                    if row["id"] != model.id { return Err("revision_conflict".into()); }
                    if let Some(limit) = model.context_window { row["context_window"] = limit.into(); }
                    if let Some(limit) = model.max_output_tokens { row["max_output_tokens"] = limit.into(); }
                } else {
                    models.push(serde_json::to_value(model).map_err(|e| e.to_string())?);
                }
            }
            saved["models"] = Value::Array(models);
            Some(next)
        }
        None => None,
    };
    let vault = next.is_none().then(|| open_vault_for_store(store)).transpose()?;
    let mut record = config_connection_to_canonical_record(store, &cfg, conn);
    record["source"] = "discover".into();
    record["catalog"]["source"] = "discover".into();
    record["updated_at_ms"] = nola_types::now_ms().into();
    store.with_write_tx(|tx| {
        if tx.get_kv(KV_APPLIED_CONFIG)? != before || tx.get_kv("web_model_profiles")? != profiles || tx.get_kv(&key)? != credential {
            return Err(nola_store::StoreError::Other("revision_conflict".into()));
        }
        write_record(tx, &original.id, record)?;
        let saved = match (next, vault) {
            (Some(next), _) => next,
            (None, Some(vault)) => prepare_config_with_vault(&vault, &cfg).map_err(nola_store::StoreError::Other)?,
            _ => return Err(nola_store::StoreError::Other("missing configuration".to_owned())),
        };
        tx.set_kv(KV_APPLIED_CONFIG, &saved)
    }).map_err(|e| e.to_string())?;
    crate::web_api::sync_web_model_profiles_cache(store);
    Ok(())
}

/// Fill missing provider limits without replacing customized limits or disabling other models.
fn merge(conn: &mut ConnectionConfig, rows: &[Value], excluded: &std::collections::HashSet<&str>) {
    let mut positions: std::collections::HashMap<_, _> = conn
        .models
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.clone(), i))
        .collect();
    for row in rows {
        let Some(id) = row.str_non_empty(&["model_id"]) else {
            continue;
        };
        if excluded.contains(id) { continue; }
        let index = positions.entry(id.to_owned()).or_insert_with(|| {
            conn.models.push(ModelEntry {
                id: id.to_owned(),
                ..Default::default()
            });
            conn.models.len() - 1
        });
        let entry = &mut conn.models[*index];
        let limit = |key: &str| row[key].as_u64().and_then(|v| usize::try_from(v).ok());
        entry.context_window = entry
            .context_window
            .or_else(|| limit("context_window").filter(|&n| n >= 512));
        entry.max_output_tokens = entry
            .max_output_tokens
            .or_else(|| limit("output_limit").filter(|&n| n > 0));
    }
}

fn catalog_client(url: &str) -> Result<reqwest::blocking::Client, String> {
    http_client(url, Scope::ConfiguredModel, Duration::from_secs(10))?
        .build().map_err(|e| format!("failed to build HTTP client: {e}"))
}

fn local_props(client: &reqwest::blocking::Client, models: &str, key: &str) -> Option<Vec<u8>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut url = Url::parse(models).ok()?;
    let base = url.path().strip_suffix("/models")?;
    url.set_path(&format!(
        "{}/props",
        base.strip_suffix("/v1").unwrap_or(base)
    ));
    // Only the path changed. Reuse this discovery's pinned host, TLS and
    // connection pool without sharing credentials or DNS pins across refreshes.
    let mut request = client.get(url).timeout(Duration::from_secs(3));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send().ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    response.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}
