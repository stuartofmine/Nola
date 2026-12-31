// SPDX-License-Identifier: AGPL-3.0-only
//! Canonical model catalog and connection snapshots for native, CLI and Web clients.
use crate::json_args::{JsonValueExt, StorageErrExt};
use nola_store::{Store, StoreError};
use nola_types::now_ms;
use serde_json::{json, Value};

pub(crate) fn is_managed(conn: &crate::config::ConnectionConfig, has_record: bool) -> bool {
    has_record || conn.id.starts_with("local:")
        || conn.provider.as_deref().is_some_and(|p| !p.is_empty() && p != "openai-compatible")
}

pub(crate) fn normalize_wire_protocol(raw: &str) -> String {
    crate::model_catalog::wire_protocol(raw).to_owned()
}

pub(crate) fn normalize_catalog_model_entry(raw: &Value, default_protocol: &str) -> Option<Value> {
    let id = raw.as_str().map(str::trim).filter(|s| !s.is_empty())
        .or_else(|| raw.str_non_empty(&["model_id", "modelId", "id"]))?;
    let strings = |keys: &[&str], fallback: &[&str]| {
        raw.arr_any(keys).map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .map(|items| json!(items)).unwrap_or_else(|| json!(fallback))
    };
    let explicit_exec = raw.val_any(&["execution_capabilities", "executionCapabilities"]);
    let raw_out_mods = raw.arr_any(&["output_modalities", "outputModalities"]);
    let inferred_img_gen = crate::model_catalog::is_image_generation_model_id(id);
    let inferred_vid_gen = crate::model_catalog::is_video_generation_model_id(id);
    let video_gen = explicit_exec
        .and_then(|v| v.bool_any(&["videoGeneration", "video_generation"]))
        .or_else(|| raw.bool_any(&["videoGeneration", "video_generation"]))
        .or_else(|| {
            raw_out_mods.map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .any(|s| s.eq_ignore_ascii_case("video"))
            })
        })
        .unwrap_or(inferred_vid_gen);
    let image_gen = explicit_exec
        .and_then(|v| v.bool_any(&["imageGeneration", "image_generation"]))
        .or_else(|| raw.bool_any(&["imageGeneration", "image_generation"]))
        .or_else(|| {
            raw_out_mods.map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .any(|s| s.eq_ignore_ascii_case("image"))
            })
        })
        .unwrap_or(inferred_img_gen);
    let output_modalities = raw_out_mods
        .filter(|arr| !arr.is_empty())
        .map(|items| json!(items.iter().filter_map(Value::as_str).collect::<Vec<_>>()))
        .unwrap_or_else(|| {
            if video_gen { json!(["video"]) }
            else if image_gen { json!(["text", "image"]) }
            else { json!(["text"]) }
        });
    let exec_caps = match explicit_exec.cloned() {
        Some(Value::Object(mut map)) => {
            map.entry("imageGeneration").or_insert_with(|| json!(image_gen));
            map.entry("image_generation").or_insert_with(|| json!(image_gen));
            map.entry("videoGeneration").or_insert_with(|| json!(video_gen));
            map.entry("video_generation").or_insert_with(|| json!(video_gen));
            Value::Object(map)
        }
        other => other.unwrap_or(Value::Null),
    };
    Some(json!({
        "model_id": id,
        "display_name": raw.str_non_empty(&["display_name", "displayName", "name"]).unwrap_or(id),
        "protocol": normalize_wire_protocol(raw.str_or(&["protocol"], default_protocol)),
        "context_window": raw.u64_any(&["context_window", "contextWindow"]),
        "output_limit": raw.u64_any(&["output_limit", "outputLimit", "max_output_tokens"]),
        "modalities": strings(&["modalities"], &["text"]),
        "output_modalities": output_modalities,
        "image_generation": image_gen,
        "imageGeneration": image_gen,
        "video_generation": video_gen,
        "videoGeneration": video_gen,
        "reasoning_levels": strings(&["reasoning_levels", "reasoningLevels"], &[]),
        "summary_supported": raw.bool_any(&["summary_supported", "summarySupported"]),
        "execution_capabilities": exec_caps,
    }))
}

pub(crate) fn normalize_chatgpt_connection_name(name: &str) -> String {
    let trimmed = name.trim();
    if let Some(stripped) = trimmed.strip_suffix(" (Sign in with ChatGPT)") {
        let clean = stripped.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    trimmed.to_string()
}

pub(crate) fn build_connection_snapshot(rec: &Value) -> Value {
    let id = rec.str_or(&["id"], "");
    let rev = rec.i64_any(&["revision"]).unwrap_or(1);
    let catalog = rec.get("catalog").cloned().unwrap_or(Value::Null);
    let assessments = rec
        .get("capability_assessments")
        .cloned()
        .unwrap_or(Value::Null);
    let mut conn_only = rec.clone();
    if let Some(obj) = conn_only.as_object_mut() {
        obj.remove("catalog");
        obj.remove("capability_assessments");
        for field in ["display_name", "name"] {
            if let Some(raw) = obj.get(field).and_then(Value::as_str) {
                let normalized = normalize_chatgpt_connection_name(raw);
                if normalized != raw {
                    obj.insert(field.into(), json!(normalized));
                }
            }
        }
    }
    json!({
        "ok": true,
        "id": id,
        "revision": rev,
        "document": {
            "format_version": 1,
            "connection": conn_only,
            "catalog": catalog,
            "capability_assessments": assessments
        }
    })
}

pub(crate) fn config_connection_to_canonical_record(
    store: &Store,
    cfg: &crate::config::AppliedConfig,
    connection: &crate::config::ConnectionConfig,
) -> Value {
    let cid = connection.id.trim();
    let extras = cfg.connection_extras.get(cid);
    let display_name = extras
        .and_then(|e| e.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(cid);
    let credential_configured = connection.credential_is_bound(extras);
    let canonical_proto = connection.model_protocol().as_str();
    let selection = store.get_kv(&format!("model_conn_selections:{cid}")).ok().flatten().unwrap_or(Value::Null);
    let inactive: Vec<_> = selection["inactive_models"].as_array().into_iter().flatten()
        .filter_map(|v| serde_json::from_value::<crate::config::ModelEntry>(v.clone()).ok()).collect();
    let mut seen = std::collections::HashSet::new();
    let models_arr: Vec<_> = connection.models.iter().chain(&inactive)
        .filter(|m| seen.insert(m.id.clone())).map(|model| {
        let caps = connection.model_capabilities(&model.id, Some(model), false);
        let display = extras.and_then(|e| e.model_names.get(&model.id)).unwrap_or(&model.id);
        json!({
            "model_id":model.id, "display_name":display, "protocol":canonical_proto,
            "context_window":model.context_window, "output_limit":model.max_output_tokens,
            "modalities":if caps.image_input { json!(["text", "image"]) } else { json!(["text"]) },
            "output_modalities":if caps.video_generation { json!(["video"]) } else if caps.image_generation { json!(["text", "image"]) } else { json!(["text"]) },
            "image_generation":caps.image_generation,
            "imageGeneration":caps.image_generation,
            "video_generation":caps.video_generation,
            "videoGeneration":caps.video_generation,
            "reasoning_levels":caps.supported_reasoning_levels,
            "summary_supported":caps.supports_reasoning_summary, "thinking_budgets":model.thinking_budgets,
            // Only what a person declared. Everything else is still read from the model's name.
            "execution_capabilities":model.capabilities.as_ref().map(|said| json!({
                "toolCalls":said.tool_calls, "imageInput":said.image_input, "reasoning":said.reasoning, "samplingParameters":said.sampling_parameters,
                "imageGeneration":caps.image_generation, "videoGeneration":caps.video_generation, "nativePdfInput":caps.native_pdf_input,
                "samplingRequiresNoReasoning":model.sampling_requires_no_reasoning, "chatOutputTokenField":model.chat_output_token_field,
            })),
        })
    }).collect();
    let catalog = json!({
        "observed_at_ms": now_ms(),
        "source": "config",
        "models": models_arr
    });
    json!({
        "id": cid,
        "display_name": display_name,
        "base_url": connection.endpoint,
        "protocols": [canonical_proto],
        "credential_configured": credential_configured,
        "account_id": Value::Null,
        "source": "nola",
        "source_id": cid,
        "enabled": true,
        "revision": selection["revision"].as_u64().unwrap_or(1),
        "capability_assessments": crate::model_catalog::assessments(store, cid, None),
        "catalog": catalog
    })
}

pub(crate) fn configured_connection_record(store: &Store, cfg: &crate::config::AppliedConfig, id: &str) -> Option<Value> {
    cfg.llm
        .connections
        .iter()
        .find(|conn| conn.id.trim() == id)
        .map(|conn| config_connection_to_canonical_record(store, cfg, conn))
}

fn record_endpoint(record: &Value) -> Option<&str> {
    record.str_non_empty(&["base_url", "endpoint", "baseURL"])
}

// The saved catalog owns model order and provider metadata. The configured
// route contains only enabled models, and can include manual additions.
// Do not attach an old catalog (or verification) to a changed endpoint.
fn project_connection(
    store: &Store, cfg: &crate::config::AppliedConfig, conn: &crate::config::ConnectionConfig, saved: Option<Value>,
) -> Value {
    let Some(mut record) = saved.filter(|row| record_endpoint(row).is_some_and(|url| conn.matches_endpoint(url))) else {
        return config_connection_to_canonical_record(store, cfg, conn);
    };
    let protocol = conn.model_protocol().as_str();
    let known: std::collections::HashSet<_> = record["catalog"].arr_any(&["models"]).into_iter().flatten()
        .filter(|m| crate::model_catalog::wire_protocol(m.str_or(&["protocol"], protocol)) == protocol)
        .filter_map(|m| m["model_id"].as_str()).collect();
    let missing: std::collections::HashSet<_> = conn.models.iter().map(|m| m.id.as_str())
        .filter(|id| !known.contains(id)).collect();
    if !missing.is_empty() {
        let mut extra = config_connection_to_canonical_record(store, cfg, conn);
        if let Some(rows) = extra["catalog"]["models"].as_array_mut() {
            rows.retain(|m| missing.contains(m.str_or(&["model_id"], "")));
            if let Some(models) = record.pointer_mut("/catalog/models").and_then(Value::as_array_mut) {
                models.append(rows);
            } else {
                record["catalog"] = extra["catalog"].take();
            }
        }
    }
    record
}

pub(crate) fn connection_records(store: &Store, cfg: &crate::config::AppliedConfig) -> Result<Vec<Value>, StoreError> {
    let mut records: std::collections::BTreeMap<_, _> = store.list_module_records::<Value>("model_connection")?
        .into_iter().filter_map(|row| Some((row.str_non_empty(&["id"])?.to_owned(), row))).collect();
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for conn in &cfg.llm.connections {
        if conn.id.is_empty() || !seen.insert(&conn.id) { continue; }
        result.push(project_connection(store, cfg, conn, records.remove(&conn.id)));
    }
    result.extend(records.into_values());
    Ok(result)
}

pub(crate) fn connection_record(store: &Store, cfg: &crate::config::AppliedConfig, id: &str)
    -> Result<Option<Value>, StoreError>
{
    let saved = store.get_module_record::<Value>("model_connection", id)?;
    Ok(match cfg.connection(id) {
        Some(conn) => Some(project_connection(store, cfg, conn, saved)),
        None => saved,
    })
}

pub(super) fn write_record(tx: &nola_store::StoreTx<'_>, id: &str, mut record: Value) -> Result<(), StoreError> {
    if let Some(mut existing) = tx.get_module_record::<Value>("model_connection", id)? {
        record["revision"] = json!(existing.i64_any(&["revision"]).unwrap_or(1).checked_add(1)
            .ok_or_else(|| StoreError::Other("revision_conflict".into()))?);
        let same_endpoint = record_endpoint(&record).is_some_and(|url| record_endpoint(&existing) == Some(url));
        let proto = record["protocols"][0].clone();
        if same_endpoint && existing["protocols"].as_array().is_some_and(|v| v.contains(&proto)) {
            if let Some(rows) = existing["catalog"]["models"].as_array() {
                let models = record["catalog"]["models"].as_array_mut().unwrap();
                models.extend(rows.iter().filter(|m| m["protocol"] != proto).cloned());
            }
            record["protocols"] = existing["protocols"].clone();
        }
        let fields = existing.as_object_mut().ok_or_else(||
            nola_store::StoreError::Other("invalid connection record".into()))?;
        for (key, value) in record.as_object().unwrap() {
            let preserve = match key.as_str() {
                "account_id" | "enabled" | "capability_assessments" | "source_id" | "source" => true,
                "display_name" => value == id,
                _ => false,
            };
            if !preserve || !fields.contains_key(key) {
                fields.insert(key.clone(), value.clone());
            }
        }
        record = existing;
    } else if matches!(record["source"].as_str(), Some("manual" | "discover")) {
        // Config-only endpoints are projected on read. Creating a managed record
        // here would remove them from the editable Web catalog.
        return Ok(());
    } else if let Some(rows) = tx.get_module_record::<Value>("model_assessments", id)? {
        record["capability_assessments"] = rows;
        tx.delete_module_record("model_assessments", id)?;
    }
    tx.put_module_record("model_connection", id, &record)?;
    Ok(())
}

pub(super) fn write_error(err: StoreError) -> (&'static str, String) {
    match err {
        StoreError::Conflict(message) => ("conflict", message),
        other => ("storage_error", other.to_string()),
    }
}

pub(crate) fn strip_credentials(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "api_key"
                        | "apiKey"
                        | "token"
                        | "access_token"
                        | "accessToken"
                        | "refresh_token"
                        | "refreshToken"
                        | "secret"
                        | "password"
                        | "authorization"
                        | "Authorization"
                )
            });
            fields.values_mut().for_each(strip_credentials);
        }
        Value::Array(rows) => rows.iter_mut().for_each(strip_credentials),
        _ => {}
    }
}

fn write_account(tx: &nola_store::StoreTx<'_>, id: &str, mut row: Value, ts: i64) -> Result<Value, StoreError> {
    let rev = tx.get_module_record::<Value>("model_account", id)?.and_then(|a| a["revision"].as_u64()).unwrap_or(0);
    row["id"] = json!(id);
    row["account_id"] = json!(id);
    row["revision"] =
        json!(rev.checked_add(1).ok_or_else(|| StoreError::Conflict("account revision exhausted".into()))?);
    row["updated_at_ms"] = json!(ts);
    strip_credentials(&mut row);
    tx.put_module_record("model_account", id, &row)?;
    Ok(row)
}

fn check_expected(scope: &str, actual: u64, payload: &Value, args: &Value) -> Outcome<()> {
    let expected = args.get("__envelope_expected_revision").or_else(|| payload.get("expected_revision"))
        .or_else(|| payload["input"].get("expected_revision")).filter(|v| !v.is_null());
    if expected.is_some_and(|e| e.as_u64() != Some(actual)) {
        return Err(("revision_conflict", json!({"scope_id":scope,"expected_revision":expected,
            "actual_revision":actual}).to_string()));
    }
    Ok(())
}

/// Compare persistent projections, including credential-only edits while a discovery request was in flight.
pub(super) struct ConnectionVersion {
    pub config: Option<Value>,
    credential: Option<Value>,
    pub stored: Option<Value>,
    pub selection: Option<Value>,
    pub revision: u64,
}

impl ConnectionVersion {
    pub fn read(store: &Store, id: &str, payload: &Value, args: &Value) -> Outcome<Self> {
        let config = store.get_kv(crate::config::KV_APPLIED_CONFIG).storage_err()?;
        let stored = store.get_module_record::<Value>("model_connection", id).storage_err()?;
        let selection = store.get_kv(&format!("model_conn_selections:{id}")).storage_err()?;
        let configured = config.as_ref().and_then(|v| v["llm"]["connections"].as_array())
            .is_some_and(|rows| rows.iter().any(|r| r["id"] == id));
        let revision = stored.as_ref().or(selection.as_ref()).and_then(|v| v["revision"].as_u64())
            .unwrap_or(u64::from(configured || stored.is_some() || selection.is_some()));
        check_expected(&format!("model_connection:{id}"), revision, payload, args)?;
        let credential = store.get_kv(&super::edit::credential_key(id)).storage_err()?;
        Ok(Self { config, stored, selection, revision, credential })
    }

    pub fn unchanged(&self, tx: &nola_store::StoreTx<'_>, id: &str) -> Result<bool, StoreError> {
        Ok(tx.get_kv(crate::config::KV_APPLIED_CONFIG)? == self.config
            && tx.get_kv(&super::edit::credential_key(id))? == self.credential
            && tx.get_module_record::<Value>("model_connection", id)? == self.stored
            && tx.get_kv(&format!("model_conn_selections:{id}"))? == self.selection)
    }
}

pub(crate) fn save_account(store: &Store, payload: &Value, args: &Value) -> Result<Value, (&'static str, String)> {
    use crate::json_args::{pick_str_non_empty, StorageErrExt};
    let input = payload.val_any(&["input", "account"]).unwrap_or(payload);
    if !input.is_object() {
        return Err(("invalid_argument", "missing account".into()));
    }
    let id = pick_str_non_empty(&[input, payload], &["id", "account_id"])
        .map(str::to_owned)
        .unwrap_or_else(nola_types::new_id);
    let prior = store.get_module_record::<Value>("model_account", &id).storage_err()?;
    let actual = prior.as_ref().and_then(|row| row["revision"].as_u64()).unwrap_or(0);
    check_expected(&format!("model_account:{id}"), actual, payload, args)?;
    let secret = input.str_non_empty(&["api_key", "apiKey", "token"]);
    let vault = secret.map(|_| crate::config::open_vault_for_store(store)).transpose().storage_err()?;
    let mirror_only = input.bool_any(&["mirror_secret_only"]).unwrap_or(false)
        || payload.bool_any(&["mirror_secret_only"]).unwrap_or(false);
    if mirror_only {
        if let (Some(existing), Some(vault), Some(value)) = (prior.as_ref(), vault.as_ref(), secret) {
            let secret_key = format!("model_account_secret:{id}");
            let already_same = vault.get_secret(&secret_key).ok().flatten().as_deref() == Some(value);
            if !already_same {
                vault.set_secret(&secret_key, value).storage_err()?;
            }
            return Ok(json!({"ok":true,"id":id,"revision":existing["revision"],"account":existing,"mirrored":true}));
        }
    }
    let row = store
        .with_write_tx(|tx| {
            if tx.get_module_record::<Value>("model_account", &id)? != prior {
                return Err(StoreError::Conflict("account changed".into()));
            }
            let row = write_account(tx, &id, input.clone(), now_ms())?;
            if let Some((vault, value)) = vault.zip(secret) {
                vault.set_secret(&format!("model_account_secret:{id}"), value)?;
            }
            Ok(row)
        })
        .map_err(write_error)?;
    Ok(json!({"ok":true,"id":id,"revision":row["revision"],"account":row}))
}

type Outcome<T> = Result<T, (&'static str, String)>;

pub(crate) fn save(store: &Store, payload: &Value, args: &Value, import: bool) -> Outcome<Value> {
    commit(store, payload, args, import, false)
}

fn catalog_models(rows: &[Value], protocol: &str) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .filter_map(|m| normalize_catalog_model_entry(m, protocol))
        .filter(|m| seen.insert((m["protocol"].clone(), m["model_id"].clone())))
        .collect()
}

fn entry(m: &Value) -> crate::config::ModelEntry {
    crate::config::ModelEntry {
        id: m["model_id"].as_str().unwrap().into(),
        context_window: m["context_window"].as_u64().map(|n| n as usize),
        max_output_tokens: m["output_limit"].as_u64().map(|n| n as usize),
        ..Default::default()
    }
}

/// Account and route revisions are independent. Publish both together so an
/// outdated editor cannot rebind a live account before its route is rejected.
struct AccountEdit {
    id: String,
    previous: Option<Value>,
    row: Value,
}

impl AccountEdit {
    fn read(store: &Store, payload: &Value, old: &Value) -> Outcome<Option<Self>> {
        let Some(row) = payload.get("account").filter(|row| row.is_object()) else { return Ok(None) };
        let id = row.str_non_empty(&["id", "account_id"]).map(str::to_owned).unwrap_or_else(nola_types::new_id);
        let previous = store.get_module_record::<Value>("model_account", &id).storage_err()?;
        let actual = previous.as_ref().and_then(|r| r["revision"].as_u64()).unwrap_or(0);
        if let Some(expected) = payload.get("expected_account_revision").filter(|v| !v.is_null()) {
            if expected.as_u64() != Some(actual) {
                return Err(("revision_conflict", json!({"scope_id": format!("model_account:{id}"),
                    "expected_revision":expected, "actual_revision":actual}).to_string()));
            }
        }
        if previous.is_some() && old["account_id"] != id {
            return Err(("conflict", "account already belongs to another connection".into()));
        }
        Ok(Some(Self { id, previous, row: row.clone() }))
    }

    fn reference(&self) -> Option<&str> {
        self.row.str_non_empty(&["credential_ref"])
    }

    fn changes_reference(&self) -> bool {
        self.reference() != self.previous.as_ref().and_then(|r| r.str_non_empty(&["credential_ref"]))
    }

    fn commit(self, tx: &nola_store::StoreTx<'_>, connection: &str, ts: i64) -> Result<(), StoreError> {
        if tx.get_module_record::<Value>("model_account", &self.id)? != self.previous {
            return Err(StoreError::Conflict("account changed".into()));
        }
        if self.previous.is_some() && self.changes_reference() &&
            tx.list_module_records::<Value>("model_connection")?.iter()
                .any(|c| c["id"] != connection && c["account_id"] == self.id)
        {
            return Err(StoreError::Conflict("account is shared with another connection".into()));
        }
        write_account(tx, &self.id, self.row, ts)?;
        Ok(())
    }
}

/// Only a server-held preview may supply an environment variable binding.
fn commit(store: &Store, payload: &Value, args: &Value, import: bool, preview: bool) -> Outcome<Value> {
    use crate::config::{self, KV_APPLIED_CONFIG};
    use crate::json_args::{pick_bool, pick_str_non_empty, StorageErrExt};
    use nola_types::new_id;

    let input = payload.val_any(&["input", "connection"]).unwrap_or(payload);
    let Some(fields) = input.as_object() else {
        return Err(("invalid_argument", "missing connection".into()));
    };
    let id = pick_str_non_empty(&[input, payload], &["id", "connection_id"]).map(str::to_owned).unwrap_or_else(new_id);
    let ts = payload.i64_any(&["updated_at_ms"]).unwrap_or_else(now_ms);
    let version = ConnectionVersion::read(store, &id, payload, args)?;
    let previous = &version.stored;
    let old = previous.as_ref().unwrap_or(&Value::Null);
    let endpoint = record_endpoint(input);
    let was_off = old["enabled"] == false;
    let online = input["enabled"].as_bool().unwrap_or(!was_off);
    let config = (preview || endpoint.is_some()).then(|| config::load_active_config(store));
    let configured = config.as_ref().is_some_and(|cfg| cfg.llm.connections.iter().any(|c| c.id == id));
    if preview {
        let current = previous.as_ref().and_then(|v| v["revision"].as_i64()).or_else(|| configured.then_some(1));
        if current.is_some() && payload["update_existing"] != true {
            return Err(("already_exists", "connection exists".into()));
        }
        if current != payload["existing_revision"].as_i64() {
            return Err(("revision_conflict", "connection changed".into()));
        }
    } else if import && (previous.is_some() || configured) && payload["update_existing"] == false {
        return Err(("conflict", "Existing connection requires update confirmation".into()));
    }
    let protocol = input["protocols"][0]
        .as_str()
        .or_else(|| input.str_non_empty(&["protocol", "wire_protocol"]))
        .or_else(|| old["protocols"][0].as_str())
        .map(normalize_wire_protocol);
    let default = protocol.as_deref().unwrap_or("chat_completions");
    let rows = payload.arr_any(&["models"]).or_else(|| input.arr_any(&["models"]));
    let models = rows.map(|rows| catalog_models(rows, default)).unwrap_or_default();
    let mut fields = fields.clone();
    if endpoint.is_none() && input["enabled"].is_boolean() {
        for (key, value) in old.as_object().into_iter().flatten() {
            fields.entry(key).or_insert_with(|| value.clone());
        }
    }
    if !online { fields.insert("enabled".into(), json!(false)); }
    for field in ["clear_catalog", "account", "update_existing", "enable_models", "clear_api_key", "clearApiKey"] {
        fields.remove(field);
    }
    let mut record = Value::Object(fields);
    record["id"] = json!(id);
    record["connection_id"] = json!(id);
    record["updated_at_ms"] = json!(ts);
    record["revision"] = json!(version.revision
        .checked_add(1)
        .ok_or(("conflict", "connection revision exhausted".to_owned()))?);
    if record["protocols"][0].as_str().is_none() && (protocol.is_some() || import) {
        record["protocols"] = json!([default]);
    }
    let clear_catalog = pick_bool(&[input, payload], &["clear_catalog"]) == Some(true);
    let activate = import && payload["enable_models"] == true;
    for key in ["catalog", "capability_assessments"] {
        if clear_catalog {
            record.as_object_mut().unwrap().remove(key);
        } else if record[key].is_null() && !old[key].is_null() {
            record[key] = old[key].clone();
        }
    }
    if import && !models.is_empty() {
        // Adding a model changes the selection only for the incoming keys.
        // Keep the rest of this endpoint's catalog, including deselected rows.
        let mut catalog = if activate && !clear_catalog && endpoint.is_some()
            && endpoint == record_endpoint(old)
            && old["protocols"] == record["protocols"]
        {
            old["catalog"]["models"].as_array().cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        let index: std::collections::HashMap<_, _> = catalog.iter().enumerate()
            .map(|(i, m)| ((m["protocol"].clone(), m["model_id"].clone()), i)).collect();
        for model in &models {
            let key = (model["protocol"].clone(), model["model_id"].clone());
            if let Some(&i) = index.get(&key) {
                catalog[i] = model.clone();
            } else {
                catalog.push(model.clone());
            }
        }
        record["catalog"] = json!({"observed_at_ms":ts,"source":input.str_or(&["source"],"manual"),"models":catalog});
    }
    let account = AccountEdit::read(store, payload, old)?;
    let clear_key = pick_bool(&[input, payload], &["clear_api_key", "clearApiKey"]) == Some(true);
    let reference = account.as_ref().and_then(AccountEdit::reference);
    let key = pick_str_non_empty(&[input, payload], &["api_key", "apiKey"]);
    let env = if preview { payload.str_non_empty(&["api_key_env"]) } else { None };
    if clear_key && (key.is_some() || env.is_some() || reference.is_some()) {
        return Err(("invalid_argument", "conflicting credential edit".into()));
    }
    if let Some(edit) = &account {
        if clear_key {
            if old["account_id"] != edit.id || edit.row["state"] != "disconnected" {
                return Err(("invalid_argument", "invalid account release".into()));
            }
            record["account_id"] = Value::Null;
        } else {
            record["account_id"] = json!(edit.id);
        }
    } else if record.get("account_id").is_none() && !old["account_id"].is_null() {
        record["account_id"] = old["account_id"].clone();
    }
    let replacing = clear_key || key.is_some() || env.is_some()
        || account.as_ref().is_some_and(|edit| edit.changes_reference() && edit.reference().is_some());
    if !replacing && old["account_id"].is_string() && old["account_id"] == record["account_id"]
        && endpoint.is_some_and(|url| record_endpoint(old).is_some_and(|old| url != old))
    {
        return Err(("invalid_credential_binding", "connection address changed".into()));
    }
    strip_credentials(&mut record);
    // Clearing the catalog is a single revision change. Never publish the new
    // endpoint with an old selection while a client makes a second write.
    let reset_route = !import && clear_catalog && endpoint.is_some();
    let mut inactive = Vec::new();
    let mut enabled = if reset_route {
        Some(Vec::new())
    } else if activate && !models.is_empty() {
        Some(
            models
                .iter()
                .map(|m| format!("{}:{}", m.str_or(&["protocol"], default), m.str_or(&["model_id"], "")))
                .collect::<Vec<_>>(),
        )
    } else if import && !configured && previous.is_none() && !activate {
        Some(Vec::new())
    } else {
        None
    };
    let route = if let Some((endpoint, mut cfg)) = endpoint.zip(config) {
        let routes = &mut cfg.llm.connections;
        let index = routes.iter().position(|c| c.id == id).unwrap_or_else(|| {
            routes.push(config::ConnectionConfig { id: id.clone(), ..Default::default() });
            routes.len() - 1
        });
        let conn = &mut routes[index];
        conn.validate_endpoint_edit(endpoint, cfg.connection_extras.get(&id), replacing)
            .map_err(|code| (code, "connection address changed".to_owned()))?;
        conn.endpoint = endpoint.to_owned();
        if import || protocol.is_some() {
            conn.protocol = Some(default.to_owned());
        }
        if let Some(provider) = input.str_non_empty(&["provider"]) {
            conn.provider = Some(provider.into());
        }
        if replacing {
            conn.api_key = key.map(str::to_owned);
            conn.api_key_env = env.map(str::to_owned);
            if reference.is_some() || cfg.connection_extras.contains_key(&id) {
                cfg.connection_extras.entry(id.clone()).or_default().credential_ref = reference.map(str::to_owned);
            }
        }
        record["credential_configured"] = json!(conn.credential_is_bound(cfg.connection_extras.get(&id))
            || record.str_non_empty(&["account_id"]).is_some());
        if reset_route {
            inactive = super::profiles::partition_route_models(conn, version.selection.as_ref(), |_, _| false)?;
            if cfg.llm.default_model.as_ref().is_some_and(|d| d.connection == id) {
                cfg.llm.default_model = None;
            }
        } else if let Some(keys) = &mut enabled {
            // Import merges into the active route. Keep pre-existing models in the picker too.
            let incoming: std::collections::HashSet<_> = models.iter().filter_map(|m| m["model_id"].as_str()).collect();
            if let Some(selection) = &version.selection {
                let suspended: std::collections::HashSet<_> = selection["enabled"].as_array().into_iter().flatten()
                    .filter_map(Value::as_str).map(|k| super::remote::split_model_key(k, &id).1).collect();
                super::profiles::partition_route_models(conn, Some(selection), |name, active|
                    active || incoming.contains(name) || (was_off && suspended.contains(name)))?;
            }
            keys.extend(
                conn.models.iter().filter(|m| !incoming.contains(m.id.as_str())).map(|m| format!("{default}:{}", m.id)),
            );
        }
        if !reset_route && (!import || activate) {
            let mut seen: std::collections::HashSet<_> = conn.models.iter().map(|m| m.id.clone()).collect();
            // Saving catalog metadata alone must not re-enable a removed model.
            if !activate {
                seen.extend(version.selection.iter().filter_map(|s| s["inactive_models"].as_array()).flatten()
                    .filter_map(|m| m["id"].as_str().map(str::to_owned)));
            }
            conn.models.extend(models.iter().map(entry).filter(|m| seen.insert(m.id.clone())));
        }
        if let Some(name) = input.str_non_empty(&["display_name", "name"]).filter(|s| *s != id) {
            cfg.connection_extras.entry(id.clone()).or_default().name = Some(name.into());
        }
        if online && preview && activate && cfg.llm.default_model.is_none() {
            cfg.llm.default_model =
                models.first().map(|m| config::DefaultModelSelection { connection: id.clone(), model: entry(m).id });
        }
        config::validate_config(&cfg).map_err(|msg| ("invalid_argument", msg))?;
        Some((cfg, config::open_vault_for_store(store).storage_err()?))
    } else {
        None
    };
    store
        .with_write_tx(|tx| {
            if !version.unchanged(tx, &id)? {
                return Err(StoreError::Conflict("connection changed during save".into()));
            }
            if let Some(edit) = account {
                edit.commit(tx, &id, ts)?;
            }
            tx.put_module_record("model_connection", &id, &record)?;
            let selected = route
                .as_ref()
                .and_then(|(cfg, _)| cfg.llm.default_model.as_ref())
                .filter(|d| d.connection == id)
                .map(|d| d.model.as_str());
            super::profiles::synchronize(tx, &record, enabled.as_deref(), selected, ts)?;
            if let Some(keys) = enabled {
                let key = format!("model_conn_selections:{id}");
                let mut selection = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
                let active: std::collections::HashSet<_> =
                    keys.iter().map(|k| super::remote::split_model_key(k, &id).1).collect();
                if reset_route {
                    selection["inactive_models"] = json!(inactive);
                    super::profiles::invalidate_web_drafts(tx, &id)?;
                } else if let Some(rows) = selection["inactive_models"].as_array_mut() {
                    rows.retain(|r| !active.contains(r.str_or(&["id"], "")));
                }
                selection["selected_model_id"] = json!(selected.map(|m| format!("{default}:{m}")));
                selection["enabled"] = json!(keys);
                selection["revision"] = record["revision"].clone();
                selection["connection_id"] = json!(id);
                selection["updated_at_ms"] = json!(ts);
                tx.set_kv(&key, &selection)?;
            }
            // Resolve the vault before entering SQLite, but defer secret writes until after conflict checks.
            if let Some((cfg, vault)) = route {
                if replacing { super::edit::bump_credential_revision(tx, &id)?; }
                let saved = config::prepare_model_edit(
                    &vault, &cfg, version.config.as_ref(), replacing.then_some(id.as_str()),
                ).map_err(StoreError::Other)?;
                tx.set_kv(KV_APPLIED_CONFIG, &saved)?;
            }
            if !reset_route && (was_off || !online) {
                super::profiles::set_endpoint_availability(tx, &record, ts)?;
            }
            Ok(())
        })
        .map_err(write_error)?;
    Ok(build_connection_snapshot(&record))
}

fn target<'a>(payload: &'a Value, args: &'a Value) -> Outcome<(&'a str, &'a Value)> {
    let input = payload.get("input").unwrap_or(payload);
    let id = crate::json_args::pick_str_non_empty(&[input, payload, args], &["connection_id", "connectionId", "id"])
        .ok_or(("invalid_argument", "missing connection_id".into()))?;
    Ok((id, input))
}

pub(crate) fn delete(store: &Store, payload: &Value, args: &Value) -> Outcome<Value> {
    use crate::config::{self, KV_APPLIED_CONFIG};
    use crate::json_args::{pick_bool, pick_i64, StorageErrExt};
    let (id, input) = target(payload, args)?;
    let delete_account = pick_bool(&[payload, input], &["delete_account"]).unwrap_or(true);
    let ts = pick_i64(&[payload, input], &["deleted_at_ms", "updated_at_ms"]).unwrap_or_else(now_ms);
    let version = ConnectionVersion::read(store, id, payload, args)?;
    let vault = config::open_vault_for_store(store).storage_err()?;
    // Edit the persisted representation without re-saving credentials of unrelated routes.
    let mut config = match version.config.clone() {
        Some(raw) => raw,
        None => config::prepare_config_with_vault(&vault, &config::load_active_config(store)).storage_err()?,
    };
    let mut removed = false;
    if let Some(rows) = config["llm"]["connections"].as_array_mut() {
        let n = rows.len();
        rows.retain(|row| row["id"] != id);
        removed = n != rows.len();
    }
    // Empty maps are omitted on save. Indexing mutably would insert null,
    // which makes the entire AppliedConfig unreadable on the next load.
    if let Some(extras) = config.get_mut("connection_extras").and_then(Value::as_object_mut) {
        extras.remove(id);
    }
    if config["llm"]["default_model"]["connection"] == id {
        config["llm"]["default_model"] = Value::Null;
    }
    store
        .with_write_tx(|tx| {
            if !version.unchanged(tx, id)? {
                return Err(StoreError::Conflict("connection changed".into()));
            }
            let account = version.stored.as_ref().and_then(|r| r.str_non_empty(&["account_id"]));
            let deleted = tx.delete_module_record("model_connection", id)? || removed;
            let count = super::profiles::remove_connection(tx, id, ts)?;
            if deleted {
                tx.set_kv(KV_APPLIED_CONFIG, &config)?;
            }
            if let Some(Value::Array(mut rows)) = tx.get_kv("web_model_profiles")? {
                let n = rows.len();
                rows.retain(|row| {
                    row["endpoint"]["id"] != id && row.str_any(&["connection_id", "connectionId"]) != Some(id)
                });
                if rows.len() != n {
                    tx.set_kv("web_model_profiles", &Value::Array(rows))?;
                }
            }
            let mut deleted_account = None;
            let mut keys = Vec::new();
            if deleted {
                keys.push(config::vault_secret_key(id));
            }
            if let Some(aid) = account.filter(|_| delete_account) {
                let shared = tx.list_module_records::<Value>("model_connection")?.iter().any(|c| c["account_id"] == aid);
                if !shared && tx.delete_module_record("model_account", aid)? {
                    keys.push(format!("model_account_secret:{aid}"));
                    deleted_account = Some(aid);
                }
            }
            if !keys.is_empty() {
                vault.delete_secrets(keys.iter().map(String::as_str))?;
            }
            Ok(json!({"ok":true,"id":id,"deleted":deleted,"removed_profiles":count,"deleted_account_id":deleted_account}))
        })
        .map_err(write_error)
}

/// Discovery updates the catalog, never the set of models authorized for routing.
pub(crate) fn refresh(store: &Store, payload: &Value, args: &Value) -> Outcome<Value> {
    use crate::json_args::pick_i64;
    let (id, input) = target(payload, args)?;
    let ts = pick_i64(&[input, payload], &["observed_at_ms"]).unwrap_or_else(now_ms);
    let version = ConnectionVersion::read(store, id, payload, args)?;
    let cfg = crate::config::load_active_config(store);
    let key = format!("model_conn_selections:{id}");
    let mut record = version.stored.clone().or_else(|| configured_connection_record(store, &cfg, id))
        .ok_or(("not_found", "model connection not found".into()))?;
    let proto =
        record["protocols"][0].as_str().or_else(|| record["protocol"].as_str()).unwrap_or("chat_completions").to_owned();
    let raw = input
        .get("models")
        .or_else(|| input.pointer("/catalog/models"))
        .or_else(|| record.pointer("/catalog/models"))
        .or_else(|| record.get("models"));
    let models = match raw {
        Some(Value::Array(rows)) => catalog_models(rows, &proto),
        None => vec![],
        _ => return Err(("invalid_argument", "invalid catalog".into())),
    };
    let rev = record["revision"].as_u64().unwrap_or(1).checked_add(1).ok_or(("conflict", "revision exhausted".into()))?;
    let route = cfg.llm.connections.iter().find(|c| c.id == id);
    let mut ids: Vec<_> = models.iter().map(|m| m["model_id"].clone()).collect();
    if ids.is_empty() {
        ids.extend(route.into_iter().flat_map(|r| &r.models).map(|m| json!(m.id)));
    }
    record["catalog"] = json!({"observed_at_ms":ts,"source":input.str_or(&["source"],"discovery"),"models":models});
    record["updated_at_ms"] = json!(ts);
    record["revision"] = json!(rev);
    store
        .with_write_tx(|tx| {
            if !version.unchanged(tx, id)? {
                return Err(StoreError::Conflict("connection changed during discovery".into()));
            }
            if version.stored.is_some() {
                tx.put_module_record("model_connection", id, &record)?;
            } else if let Some(route) = route {
                let mut selection = version.selection.unwrap_or_else(|| {
                    json!({"connection_id":id,
                "enabled":route.models.iter().map(|m|format!("{proto}:{}",m.id)).collect::<Vec<_>>()})
                });
                let mut inactive = selection["inactive_models"].as_array().cloned().unwrap_or_default();
                let mut seen: std::collections::HashSet<_> = route.models.iter().map(|m| m.id.clone()).collect();
                seen.extend(inactive.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)));
                for m in &models {
                    if seen.insert(m["model_id"].as_str().unwrap().to_owned()) {
                        inactive.push(json!(entry(m)));
                    }
                }
                selection["inactive_models"] = json!(inactive);
                selection["revision"] = json!(rev);
                tx.set_kv(&key, &selection)?;
            }
            super::profiles::synchronize(tx, &record, None, None, ts)
        })
        .map_err(write_error)?;
    let mut snapshot = build_connection_snapshot(&record);
    snapshot["connection_id"] = json!(id);
    snapshot["models"] = json!(ids);
    snapshot["refreshed_at_ms"] = json!(ts);
    Ok(snapshot)
}
