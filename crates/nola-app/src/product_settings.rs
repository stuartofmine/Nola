// SPDX-License-Identifier: AGPL-3.0-only
//! Product settings and their existing execution/Host projections. All writers
//! update the same revision and projections in one SQLite transaction.

use crate::answering::{self, INSTRUCTIONS, STYLE};
use crate::config::{self, PRODUCT_SETTING_IMAGE_MODEL, PRODUCT_SETTING_SUBAGENT_ROUTING, PRODUCT_SETTING_VIDEO_MODEL};
use crate::execution_backends::PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE;
use crate::json_args::JsonValueExt;
use nola_store::db::organization::{self, ARCHIVE_DAYS, GROUP_WORKSPACES, WORKSPACE_ORDER};
use nola_store::{db::{next_product_setting_revision, product_setting_revision}, Store, StoreError, StoreTx};
use serde_json::{json, Value};

const PERMISSION: &str = "assistant.default_permission_profile";
const MEMORY: &str = "assistant.memory.enabled";
const DEFAULT_BACKEND: &str = "assistant.default_execution_backend";
const DEFAULT_EFFORT: &str = "assistant.default_reasoning_effort";
const PREFERENCES: &[(&str, &str)] = &[
    (PERMISSION, "permission_profile"),
    (MEMORY, "auto_recall_memory"),
    ("assistant.hooks.enabled", "hooks_enabled"),
    ("assistant.hooks.plugin_enabled", "plugin_hooks_enabled"),
    (PRODUCT_SETTING_EXTERNAL_MCP_BRIDGE, "external_agent_mcp_bridge_enabled"),
    (INSTRUCTIONS, "custom_system_prompt"),
];

fn scalar(value: &Value) -> &Value {
    value.get("value").unwrap_or(value)
}

pub(crate) fn validate(key: &str, value: &Value) -> Result<(), String> {
    let scalar = scalar(value);
    if key == PERMISSION {
        nola_types::PermissionProfile::parse_strict(scalar.as_str().ok_or("invalid permission profile")?)
            .map_err(|e| e.to_string())?;
    } else if key == DEFAULT_BACKEND {
        backend_id(scalar).ok_or("unknown execution backend")?;
    } else if key == DEFAULT_EFFORT {
        effort_level(scalar).ok_or("unknown reasoning effort")?;
    } else if key == STYLE {
        answering::style_id(scalar).ok_or("unknown response style")?;
    } else if key == INSTRUCTIONS {
        scalar.as_str().ok_or("custom instructions must be a text")?;
    } else if key == WORKSPACE_ORDER && organization::workspace_order(scalar).is_none() {
        return Err("workspace order must contain only workspace keys".into());
    } else if key == ARCHIVE_DAYS && organization::archive_days(scalar).is_none() {
        return Err("invalid conversation archive threshold".into());
    } else if (key == GROUP_WORKSPACES || PREFERENCES.iter().any(|(k, _)| key == *k)) && !scalar.is_boolean() {
        return Err(format!("{key} requires a boolean"));
    }
    Ok(())
}

fn backend_id(value: &Value) -> Option<&'static str> {
    let id = value.as_str()?.trim();
    if id.eq_ignore_ascii_case("nola") { return Some("nola"); }
    nola_types::ExternalAgentId::parse(id).map(|agent| agent.as_str())
}

fn effort_level(value: &Value) -> Option<String> {
    let level = value.as_str()?.trim().to_ascii_lowercase();
    if matches!(level.as_str(), "" | "auto" | "automatic" | "default") { return Some("automatic".into()); }
    crate::runtime_state::normalize_reasoning_effort(Some(&level))
}

/// What a new chat starts with and how Nola answers in all of them. Every client of this Core
/// reads and writes the same choices. A null one has never been made.
pub(crate) fn assistant_defaults(store: &Store, locale: crate::tui::i18n::TuiLocale) -> Value {
    let saved = |key| store.get_product_setting(key);
    json!({
        "default_execution_backend": saved(DEFAULT_BACKEND).as_ref().map(scalar).and_then(backend_id),
        "default_reasoning_effort": saved(DEFAULT_EFFORT).as_ref().map(scalar).and_then(effort_level),
        "external_agents": crate::execution_backends::external_agent_defaults(store),
        "response_style": answering::saved_style(store).unwrap_or(answering::DEFAULT_STYLE),
        "response_styles": answering::catalog(locale),
        "custom_instructions": answering::instructions(store),
    })
}

/// Changes only the submitted choices, after checking all of them.
pub(crate) fn patch_assistant_defaults(store: &Store, patch: &Value, locale: crate::tui::i18n::TuiLocale, ts: i64) -> Result<Value, (&'static str, String)> {
    let invalid = |message: String| ("invalid_argument", message);
    let mut settings = Vec::new();
    for (key, field) in [
        (DEFAULT_BACKEND, "default_execution_backend"), (DEFAULT_EFFORT, "default_reasoning_effort"),
        (STYLE, "response_style"), (INSTRUCTIONS, "custom_instructions"),
    ] {
        let Some(value) = patch.get(field) else { continue };
        let value = match key {
            DEFAULT_BACKEND => backend_id(value).map(ToString::to_string),
            DEFAULT_EFFORT => effort_level(value),
            STYLE => answering::style_id(value).map(ToString::to_string),
            _ => value.as_str().map(|text| text.trim().to_owned()),
        }.ok_or_else(|| invalid(format!("invalid {field}")))?;
        settings.push((key, json!({"schemaVersion":1, "value":value})));
    }
    let agents = match patch.get("external_agents") {
        None => Vec::new(),
        Some(value) => value.as_object().ok_or_else(|| invalid("external_agents must be an object".into()))?.iter()
            .map(|(id, choice)| match nola_types::ExternalAgentId::parse(id) {
                Some(agent) if choice.is_object() => Ok((agent.as_str(), choice)),
                _ => Err(invalid(format!("invalid external agent '{id}'"))),
            }).collect::<Result<Vec<_>, _>>()?,
    };
    if settings.is_empty() && agents.is_empty() { return Err(invalid("nothing to change".into())); }
    for (key, value) in settings {
        let text = value.to_string();
        write(store, key, Some((value, text)), None, false, ts)?;
    }
    for (id, choice) in agents {
        let models: serde_json::Map<String, Value> = ["default_model_id", "enabled_model_ids", "default_reasoning_effort"]
            .into_iter().filter_map(|field| Some((field.to_string(), choice.get(field)?.clone()))).collect();
        crate::execution_backends::set_external_agent_profile(store, id, &Value::Object(models))
            .map_err(|message| ("storage_error", message))?;
    }
    Ok(assistant_defaults(store, locale))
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
    if key != PERMISSION && key != INSTRUCTIONS {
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
    let video = key == PRODUCT_SETTING_VIDEO_MODEL;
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
    } else if video {
        config::apply_video_model_value(input.unwrap_or(&Value::Null), &mut llm);
    } else {
        config::apply_image_model_value(input.unwrap_or(&Value::Null), &mut llm);
    }
    let next = if routing {
        config::subagent_routing_setting_value(&llm)
    } else if video {
        config::video_model_setting_value(&llm)
    } else {
        config::image_model_setting_value(&llm)
    };
    if let Some(raw) = config.as_mut() {
        let object = raw.as_object_mut().ok_or_else(|| StoreError::Other("invalid model settings".into()))?;
        let llm_obj = object.entry("llm").or_insert_with(|| json!({})).as_object_mut()
            .ok_or_else(|| StoreError::Other("invalid llm settings".into()))?;
        if routing {
            llm_obj.extend(next.as_object().cloned().unwrap_or_default());
        } else if video {
            llm_obj.insert("default_video_model".into(), json!(llm.default_video_model));
        } else {
            llm_obj.insert("default_image_model".into(), json!(llm.default_image_model));
        }
        tx.set_kv(config::KV_APPLIED_CONFIG, raw)?;
    }
    Ok(next)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatDefaultModelSelection {
    Automatic,
    Profile(String),
}

pub(crate) fn parse_chat_default_model_config(raw: &str) -> Result<ChatDefaultModelSelection, String> {
    let parsed: Value = serde_json::from_str(raw).map_err(|e| format!("invalid chat.default_model JSON: {e}"))?;
    chat_default_selection(&parsed)
}

pub(crate) fn chat_default_model(store: &Store) -> Result<ChatDefaultModelSelection, String> {
    let record = store.get_kv("product_setting:chat.default_model").map_err(|e| e.to_string())?;
    match record.as_ref().and_then(nola_store::db::unwrap_product_setting_value) {
        Some(value) => chat_default_selection(value),
        None => Ok(ChatDefaultModelSelection::Automatic),
    }
}

fn chat_default_selection(parsed: &Value) -> Result<ChatDefaultModelSelection, String> {
    let Some(obj) = parsed.as_object() else { return Err("chat.default_model must be a JSON object".into()); };
    if obj.len() != 2 || !obj.contains_key("version") || !obj.contains_key("selection") {
        return Err("chat.default_model must contain exact keys 'version' and 'selection'".into());
    }
    if obj.i64_any(&["version"]) != Some(1) { return Err("chat.default_model version must be 1".into()); }
    let Some(sel) = obj.get("selection").and_then(|v| v.as_object()) else {
        return Err("chat.default_model selection must be a JSON object".into());
    };
    match sel.str_any(&["kind"]) {
        Some("automatic") if sel.len() == 1 => Ok(ChatDefaultModelSelection::Automatic),
        Some("profile") if sel.len() == 2 => {
            let pid = sel.str_non_empty(&["profile_id"]).ok_or_else(|| {
                    "chat.default_model profile selection requires non-empty 'profile_id'".to_string()
                })?;
            Ok(ChatDefaultModelSelection::Profile(pid.to_string()))
        }
        _ => Err("chat.default_model selection must be {kind:'automatic'} or {kind:'profile',profile_id}".into()),
    }
}

fn persist_setting(
    tx: &StoreTx<'_>, key: &str, value: &Value, value_json: &str, revision: u64, ts: i64,
) -> Result<(), StoreError> {
    tx.set_kv(&format!("product_setting:{key}"), &json!({
        "__nola_setting": true, "key": key, "value": value, "value_json": value_json,
        "revision": revision, "updated_at_ms": ts,
    }))
}

/// Reset only an explicit default whose profile is being removed in this
/// transaction. Re-read the choice under the writer lock so a concurrent
/// change to another provider wins. Leave unrelated or unknown formats alone.
pub(crate) fn reset_removed_chat_default<'a>(
    tx: &StoreTx<'_>, removed: impl Iterator<Item = &'a str>, ts: i64,
) -> Result<(), StoreError> {
    const KEY: &str = "chat.default_model";
    let mut removed = removed.peekable();
    if removed.peek().is_none() { return Ok(()); }
    let Some(raw) = tx.get_kv("product_setting:chat.default_model")? else { return Ok(()) };
    let Some(value) = nola_store::db::unwrap_product_setting_value(&raw) else { return Ok(()) };
    if let Ok(ChatDefaultModelSelection::Profile(id)) = chat_default_selection(value) {
        if removed.any(|removed_id| removed_id == id) {
            let next = next_product_setting_revision(Some(&raw))?;
            let automatic = json!({"version": 1, "selection": {"kind": "automatic"}});
            persist_setting(tx, KEY, &automatic, &automatic.to_string(), next, ts)?;
        }
    }
    Ok(())
}

pub(crate) fn write(
    store: &Store, key: &str, input: Option<(Value, String)>, expected: Option<u64>, checked: bool, ts: i64,
) -> Result<Value, (&'static str, String)> {
    let stored_key = nola_store::db::setting_storage_key(key);
    let compact = if stored_key == nola_store::db::COMPACT_SETTING {
        input.as_ref().map(|(val, _)| nola_store::db::compaction_setting_percent(key, val))
            .transpose().map_err(|e| ("invalid_argument", e))?
    } else { None };
    let model_slot = matches!(key, PRODUCT_SETTING_SUBAGENT_ROUTING | PRODUCT_SETTING_IMAGE_MODEL | PRODUCT_SETTING_VIDEO_MODEL);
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
            let stored_json = stored.as_ref().map(Value::to_string);
            persist_setting(tx, stored_key, persisted, stored_json.as_deref().unwrap_or(&val_json), next, ts)?;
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
