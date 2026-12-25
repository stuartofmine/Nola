// SPDX-License-Identifier: Apache-2.0
//! Product settings and their existing execution/Host projections. All writers
//! update the same revision and projections in one SQLite transaction.

use crate::config::{self, PRODUCT_SETTING_IMAGE_MODEL, PRODUCT_SETTING_SUBAGENT_ROUTING};
use crate::execution_backends::PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE;
use nola_store::db::organization::{self, ARCHIVE_DAYS, GROUP_WORKSPACES, WORKSPACE_ORDER};
use nola_store::{db::{next_product_setting_revision, product_setting_revision}, Store, StoreError, StoreTx};
use serde_json::{json, Value};

const PERMISSION: &str = "assistant.default_permission_profile";
const MEMORY: &str = "assistant.memory.enabled";
const PREFERENCES: &[(&str, &str)] = &[
    (PERMISSION, "permission_profile"),
    (MEMORY, "auto_recall_memory"),
    ("assistant.hooks.enabled", "hooks_enabled"),
    ("assistant.hooks.plugin_enabled", "plugin_hooks_enabled"),
    (PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE, "external_agent_mcp_bridge_enabled"),
];

fn scalar(value: &Value) -> &Value {
    value.get("value").unwrap_or(value)
}

pub(crate) fn validate(key: &str, value: &Value) -> Result<(), String> {
    let scalar = scalar(value);
    if key == PERMISSION {
        nola_types::PermissionProfile::parse_strict(scalar.as_str().ok_or("invalid permission profile")?)
            .map_err(|e| e.to_string())?;
    } else if key == WORKSPACE_ORDER && organization::workspace_order(scalar).is_none() {
        return Err("workspace order must contain only workspace keys".into());
    } else if key == ARCHIVE_DAYS && organization::archive_days(scalar).is_none() {
        return Err("invalid conversation archive threshold".into());
    } else if (key == GROUP_WORKSPACES || PREFERENCES.iter().any(|(k, _)| key == *k)) && !scalar.is_boolean() {
        return Err(format!("{key} requires a boolean"));
    }
    Ok(())
}

fn project_agent_value(
    tx: &StoreTx<'_>, settings: &mut Value, key: &str, field: &str, value: Option<&Value>,
) -> Result<(), StoreError> {
    let fields = settings.as_object_mut().ok_or_else(|| StoreError::Other("invalid agent settings".into()))?;
    if key == PERMISSION { fields.remove("permissionProfile"); }
    if key == MEMORY {
        fields.remove("auto_recall_memory_default");
        fields.remove("memory_auto_recall");
    }
    if let Some(value) = value {
        fields.insert(field.into(), value.clone());
    } else {
        fields.remove(field);
    }
    if key != PERMISSION {
        let projection = if key == MEMORY { "assistant_memory_default" } else { key };
        if let Some(value) = value {
            let raw = if key == MEMORY { json!({"enabled":value}) } else { value.clone() };
            tx.set_kv(projection, &raw)?;
        } else {
            tx.delete_kv(projection)?;
        }
    }
    Ok(())
}

/// Web and policy patches only affect explicitly submitted preferences.
pub(crate) fn project_agent_patch(
    tx: &StoreTx<'_>, settings: &mut Value, patch: &Value,
) -> Result<(), StoreError> {
    for &(key, field) in PREFERENCES {
        let input = match key {
            PERMISSION => patch.get(field).or_else(|| patch.get("permissionProfile")),
            MEMORY => patch.get(field).or_else(|| patch.get("auto_recall_memory_default")).or_else(|| patch.get("memory_auto_recall")),
            _ => patch.get(field),
        };
        let Some(value) = input else { continue };
        validate(key, value).map_err(StoreError::Other)?;
        let value = scalar(value);
        project_agent_value(tx, settings, key, field, Some(value))?;
        let name = format!("product_setting:{key}");
        let raw = tx.get_kv(&name)?;
        if let Some(saved) = raw.as_ref().and_then(nola_store::db::unwrap_product_setting_value) {
            if scalar(saved) == value { continue; }
        }
        let wrapped = json!({"schemaVersion":1, "value":value});
        let envelope = config::product_setting_envelope(key, raw.as_ref(), wrapped)?;
        tx.set_kv(&name, &envelope)?;
    }
    Ok(())
}

fn project_native_setting(tx: &StoreTx<'_>, key: &str, value: Option<&Value>) -> Result<(), StoreError> {
    let Some(&(_, field)) = PREFERENCES.iter().find(|(k, _)| *k == key) else { return Ok(()) };
    let mut settings = tx.get_kv("agent_settings")?.unwrap_or_else(|| json!({}));
    project_agent_value(tx, &mut settings, key, field, value.map(scalar))?;
    tx.set_kv("agent_settings", &settings)
}

/// Patch routing slots in the persisted object without serializing a hydrated
/// API key, rewriting a vault, or dropping unrelated provider-specific fields.
fn project_model_slots(
    tx: &StoreTx<'_>, key: &str, previous: Option<&Value>, defaults: &config::LlmSection, input: Option<&Value>,
) -> Result<Value, StoreError> {
    let mut config = tx.get_kv(config::KV_APPLIED_CONFIG)?;
    let mut llm = config.as_ref().and_then(|v| v.get("llm"))
        .map(|value| serde_json::from_value(value.clone())).transpose()?.unwrap_or_else(|| defaults.clone());
    let routing = key == PRODUCT_SETTING_SUBAGENT_ROUTING;
    if routing {
        if let Some(old) = previous.and_then(nola_store::db::unwrap_product_setting_value).and_then(Value::as_object) {
            config::apply_subagent_routing_object(old, &mut llm);
        }
        if let Some(fields) = input.and_then(Value::as_object) {
            config::apply_subagent_routing_object(fields, &mut llm);
        } else {
            llm.default_subagent_model = None;
            llm.fast_model = None;
            llm.strong_model = None;
        }
    } else {
        config::apply_image_model_value(input.unwrap_or(&Value::Null), &mut llm);
    }
    let next = if routing { config::subagent_routing_setting_value(&llm) } else { config::image_model_setting_value(&llm) };
    if let Some(raw) = config.as_mut() {
        let object = raw.as_object_mut().ok_or_else(|| StoreError::Other("invalid model settings".into()))?;
        let llm_obj = object.entry("llm").or_insert_with(|| json!({})).as_object_mut()
            .ok_or_else(|| StoreError::Other("invalid llm settings".into()))?;
        if routing {
            llm_obj.extend(next.as_object().cloned().unwrap_or_default());
        } else {
            llm_obj.insert("default_image_model".into(), json!(llm.default_image_model));
        }
        tx.set_kv(config::KV_APPLIED_CONFIG, raw)?;
    }
    Ok(next)
}

pub(crate) fn write(
    store: &Store, key: &str, input: Option<(Value, String)>, expected: Option<u64>, checked: bool, ts: i64,
) -> Result<Value, (&'static str, String)> {
    let stored_key = nola_store::db::setting_storage_key(key);
    let compact = if stored_key == nola_store::db::COMPACT_SETTING {
        input.as_ref().map(|(val, _)| nola_store::db::compaction_setting_percent(key, val))
            .transpose().map_err(|e| ("invalid_argument", e))?
    } else { None };
    let model_slot = matches!(key, PRODUCT_SETTING_SUBAGENT_ROUTING | PRODUCT_SETTING_IMAGE_MODEL);
    let defaults = model_slot.then(|| config::load_active_config(store).llm);
    let result = store.with_write_tx(|tx| {
        let name = format!("product_setting:{stored_key}");
        let raw = nola_store::db::read_setting_record(stored_key, |name| tx.get_kv(name))?;
        let exists = raw.as_ref().is_some_and(|v| v["__nola_setting"] != true || v["deleted"] != true);
        let revision = if exists { product_setting_revision(raw.as_ref()) } else { 0 };
        if let Some(expected) = expected {
            if expected != revision || (checked && !exists && !model_slot) {
                return Err(StoreError::Conflict(format!("product_setting '{key}' revision conflict: expected {expected}, actual {revision}")));
            }
        } else if checked && exists {
            return Err(StoreError::Conflict(format!("product_setting '{key}' already exists at revision {revision}")));
        }
        // Deleted settings are absent for compare-and-set, but keep monotonic
        // revisions so an older editor cannot overwrite a recreated setting.
        let next = next_product_setting_revision(raw.as_ref())?;
        let mut value = input;
        if let Some(defaults) = &defaults {
            let normalized = project_model_slots(tx, key, raw.as_ref(), defaults, value.as_ref().map(|v| &v.0))?;
            if value.is_some() { value = Some((normalized.clone(), normalized.to_string())); }
        }
        project_native_setting(tx, key, value.as_ref().map(|v| &v.0))?;
        if let Some((mut val, mut val_json)) = value {
            if let Some(percent) = compact {
                val = if key == nola_store::db::MOBILE_CHAT_SETTING {
                    json!({"schemaVersion":1,"autoCompactTriggerPercent":percent})
                } else if val.get("value").is_some() {
                    json!({"schemaVersion":1,"value":percent})
                } else { json!(percent) };
                val_json = val.to_string();
            }
            let stored = if key != stored_key { compact.map(Value::from) } else { None };
            let persisted = stored.as_ref().unwrap_or(&val);
            tx.set_kv(&name, &json!({
                "__nola_setting":true, "key":stored_key, "value":persisted,
                "value_json":if stored.is_some() { persisted.to_string() } else { val_json.clone() },
                "revision":next, "updated_at_ms":ts
            }))?;
            Ok(json!({"key":key, "value_json":val_json, "value":val, "revision":next, "updated_at_ms":ts, "ok":true}))
        } else {
            tx.set_kv(&name, &json!({"__nola_setting":true,"deleted":true,"revision":next,"updated_at_ms":ts}))?;
            Ok(json!({"key":key,"deleted":exists,"revision":next,"ok":true}))
        }
    }).map_err(|e| match e {
        StoreError::Conflict(msg) => ("revision_conflict", msg),
        err => ("storage_error", err.to_string()),
    })?;
    if model_slot || matches!(stored_key, nola_store::db::COMPACT_SETTING | ARCHIVE_DAYS) || PREFERENCES.iter().any(|(k, _)| *k == key) {
        crate::web_api::invalidate_read_caches(store.instance_id());
    }
    Ok(result)
}
