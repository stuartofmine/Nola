// SPDX-License-Identifier: AGPL-3.0-only
//! Turn a model or a whole connection on and off. The switch counts at once in every
//! client: Core finds who owns the connection, keeps all its other values and names the
//! default model that is left, so that a client can offer to undo.

use super::{chatgpt_plan, connections, profiles, remote, routing};
use crate::config::{load_active_config, DefaultModelSelection};
use crate::json_args::{pick_str_non_empty, JsonValueExt, StorageErrExt};
use nola_store::Store;
use serde_json::{json, Value};
use std::collections::HashSet;

type Outcome<T> = Result<T, (&'static str, String)>;

fn invalid(message: &str) -> (&'static str, String) { ("invalid_argument", message.into()) }

pub(crate) fn set(store: &Store, payload: &Value, args: &Value) -> Outcome<Value> {
    let input = payload.get("input").unwrap_or(payload);
    if let Some(profile) = input.str_non_empty(&["profile_id", "profileId"]) { return set_profile(store, profile, input); }
    let id = pick_str_non_empty(&[input, args], &["connection_id", "connectionId"]).ok_or_else(|| invalid("missing connection_id"))?;
    let on = input.bool_any(&["enabled"]).ok_or_else(|| invalid("missing enabled"))?;
    let models: Option<Vec<String>> = input.val_any(&["model_ids", "modelIds"]).filter(|v| !v.is_null()).map(|rows| {
        let names: Option<Vec<_>> = rows.as_array()
            .and_then(|rows| rows.iter().map(|name| name.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)).collect());
        names.filter(|names| !names.is_empty()).ok_or_else(|| invalid("invalid model_ids"))
    }).transpose()?;
    // Undo brings back the default that turning the model off took away.
    let wanted = input.str_non_empty(&["default_model_id", "defaultModelId"]).filter(|_| on).map(|key| remote::split_model_key(key, id).1);
    // A phone keeps its default under its own name. Losing that model must leave it another one.
    let pinned = pinned_profile(store).is_some() || (on && input.bool_any(&["default_pinned"]) == Some(true));
    let before = default_model(store);
    let changed = switched(store, id, models.as_deref(), on);
    again(|| {
        if chatgpt_plan::is_plan_reference(id) { return chatgpt_plan::set_models_on(store, id, plain(models.as_deref(), id).as_deref(), on); }
        switch(store, id, models.as_deref(), on)
    })?;
    again(|| settle_default(store, id, wanted))?;
    if pinned && pinned_profile(store).is_none() {
        let choice = routing::default_choice(store, &load_active_config(store));
        if let Some(name) = choice.and_then(|choice| profile_name(store, &choice)) { save_pinned(store, Some(&name))?; }
    }
    crate::web_api::sync_web_model_profiles_cache(store);
    crate::web_api::invalidate_read_caches(store.instance_id());
    let after = default_model(store);
    let (notice, undo) = if on || changed.is_empty() { (Value::Null, Value::Null) } else { (notice(store, &before, &after, changed.len()), undo(id, models.is_some(), changed, &before, &after, pinned)) };
    Ok(json!({
        "ok": true, "connection_id": id, "model_ids": models, "enabled": on, "default_model": after,
        "previous_default_model": if before == after { Value::Null } else { before }, "notice": notice, "undo": undo,
    }))
}

/// A phone knows a model by its profile. One that belongs to a connection is switched there,
/// one that only this device has is switched itself.
fn set_profile(store: &Store, id: &str, input: &Value) -> Outcome<Value> {
    let on = input.bool_any(&["enabled"]).ok_or_else(|| invalid("missing enabled"))?;
    let models = profiles::list_with_off(store)?["items"].as_array_mut().map(std::mem::take).unwrap_or_default();
    let row = models.iter().find(|row| row["id"] == id).ok_or_else(|| ("not_found", format!("model '{id}' not found")))?;
    let source = profiles::source(row);
    let connection = match id.split_once('/') {
        Some((account, model)) if chatgpt_plan::is_plan_reference(account) => Some((account, model.to_owned())),
        _ => source.str_non_empty(&["connectionID"]).map(|connection| (connection,
            format!("{}:{}", source.str_or(&["wireProtocol"], "chat_completions"), row.str_or(&["model_name"], "")))),
    };
    if let Some((connection, model)) = connection {
        return set(store, &json!({"connection_id": connection, "model_ids": [model], "enabled": on}), &Value::Null);
    }
    let changed = row["enabled"] != on;
    profiles::set_enabled(store, id, on)?;
    let is_default = pinned_profile(store).as_deref() == Some(id);
    let (mut notice, mut undo) = (Value::Null, Value::Null);
    if changed && !on {
        undo = json!({"type": "set_availability", "profile_id": id, "enabled": true});
        if is_default {
            // The next model of the same address comes first, as for a connection.
            let next = models.iter().filter(|other| other["id"] != id && other["enabled"] != false && other["only_media"] != true && other["runtime"] == "remote")
                .min_by_key(|other| profiles::source(other)["baseURL"] != source["baseURL"]);
            save_pinned(store, next.and_then(|row| row.str_non_empty(&["id"])))?;
            undo["default_profile"] = json!(true);
            notice = next.map_or_else(|| json!({"text": "defaultNone"}),
                |row| json!({"text": "defaultMoved", "name": row.str_non_empty(&["display_name"]).unwrap_or_else(|| row.str_or(&["model_name"], ""))}));
        }
    } else if on && input["default_profile"] == true {
        save_pinned(store, Some(id))?;
    }
    crate::web_api::invalidate_read_caches(store.instance_id());
    Ok(json!({"ok": true, "profile_id": id, "enabled": on, "notice": notice, "undo": undo}))
}

/// A native client names a model with its protocol, because one connection may offer it through two.
fn plain(models: Option<&[String]>, id: &str) -> Option<Vec<String>> {
    models.map(|models| models.iter().map(|key| remote::split_model_key(key, id).1.to_owned()).collect())
}

/// Every model with its state, as all clients list them.
fn rows(store: &Store) -> Vec<Value> {
    let mut all = crate::web_api::build_model_profiles_response(store);
    chatgpt_plan::add_profiles(store, &mut all);
    all["profiles"].as_array_mut().map(std::mem::take).unwrap_or_default()
}

/// The models that this press really changes, as the client named them. Undo must not turn on one that was off before.
fn switched(store: &Store, id: &str, models: Option<&[String]>, on: bool) -> Vec<String> {
    let rows: Vec<Value> = rows(store).into_iter().filter(|row| row["endpoint"]["id"] == id).collect();
    let Some(chosen) = models else {
        return rows.iter().filter(|row| row["endpoint"]["enabled"] != on && (on || row["enabled"] == true)).map(|row| row.str_or(&["modelName"], "").to_owned()).collect();
    };
    chosen.iter().filter(|key| rows.iter().any(|row| row["enabled"] != on && row["modelName"] == remote::split_model_key(key, id).1)).cloned().collect()
}

/// What a person should hear about: a switch that did more than it shows. `text` names a shared sentence.
fn notice(store: &Store, before: &Value, after: &Value, count: usize) -> Value {
    if before != after && after.is_null() { return json!({"text": "defaultNone"}); }
    if before != after {
        let name = rows(store).into_iter().find(|row| row["endpoint"]["id"] == after["connection_id"] && row["modelName"] == after["model_id"])
            .and_then(|row| row.str_non_empty(&["displayName"]).map(str::to_owned)).unwrap_or_else(|| after.str_or(&["model_id"], "").to_owned());
        return json!({"text": "defaultMoved", "name": name});
    }
    if count > 1 { json!({"text": "turnedOff", "count": count}) } else { Value::Null }
}

/// The same command the other way round, with the default model that was lost.
fn undo(id: &str, models: bool, changed: Vec<String>, before: &Value, after: &Value, pinned: bool) -> Value {
    let mut back = json!({"type": "set_availability", "connection_id": id, "enabled": true});
    if models { back["model_ids"] = json!(changed); }
    if before != after && before["connection_id"] == id {
        back["default_model_id"] = before["model_id"].clone();
        if pinned { back["default_pinned"] = json!(true); }
    }
    back
}

/// A person pressed a switch. Another edit in the same moment is no reason to refuse it.
pub(super) fn again(mut run: impl FnMut() -> Outcome<()>) -> Outcome<()> {
    for pause in [5, 20, 60, 150] {
        match run() {
            Err(("revision_conflict" | "conflict", _)) => std::thread::sleep(std::time::Duration::from_millis(pause)),
            done => return done,
        }
    }
    run()
}

fn switch(store: &Store, id: &str, models: Option<&[String]>, on: bool) -> Outcome<()> {
    let cfg = load_active_config(store);
    let record = store.get_module_record::<Value>("model_connection", id).storage_err()?;
    let route = cfg.llm.connections.iter().find(|conn| conn.id == id);
    if record.is_none() && route.is_none() { return Err(("not_found", format!("model connection '{id}' not found"))); }
    if !route.map_or(true, |conn| connections::is_managed(conn, record.is_some())) { return switch_manual(store, id, models, on); }
    let whole = |record: Option<&Value>| {
        let mut change = json!({"input": {"id": id, "enabled": on}});
        change["expected_revision"] = record.map_or(Value::Null, |row| row["revision"].clone());
        connections::save(store, &change, &Value::Null, false).map(drop)
    };
    let Some(models) = models else { return whole(record.as_ref()) };
    let record = match record {
        Some(record) => record,
        None => connections::configured_connection_record(store, &cfg, id).ok_or_else(|| ("not_found", id.to_owned()))?,
    };
    let selection = store.get_kv(&format!("model_conn_selections:{id}")).storage_err()?;
    let default = record["protocols"][0].as_str().unwrap_or("chat_completions").to_owned();
    let mut keys: Vec<String> = match selection.as_ref().and_then(|row| row["enabled"].as_array()) {
        Some(rows) => rows.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => route.into_iter().flat_map(|conn| &conn.models).map(|model| format!("{default}:{}", model.id)).collect(),
    };
    let asked: Vec<_> = models.iter().map(|key| remote::split_model_key(key, id)).collect();
    let same = |key: &str, (protocol, name): (Option<&str>, &str)| {
        let (kept, model) = remote::split_model_key(key, id);
        model == name && (protocol.is_none() || kept.is_none() || protocol == kept)
    };
    // All models of a connection that is off are shown as off. Turning on one of them means this one.
    let wakes = on && record["enabled"] == false;
    if wakes { keys.clear(); }
    if on {
        let listed = record["catalog"]["models"].as_array();
        for model in asked {
            if keys.iter().any(|key| same(key, model)) { continue; }
            let protocol = model.0.or_else(|| listed.into_iter().flatten().filter(|row| row["model_id"] == model.1)
                .map(|row| row.str_or(&["protocol"], &default)).min_by_key(|protocol| *protocol != default)).unwrap_or(&default);
            keys.push(format!("{protocol}:{}", model.1));
        }
    } else {
        keys.retain(|key| !asked.iter().any(|model| same(key, *model)));
    }
    let revision = record["revision"].as_u64().unwrap_or(1);
    profiles::configure(store, &json!({"connection_id": id, "enabled_model_ids": keys, "expected_revision": revision}), &Value::Null, false)?;
    if wakes { whole(store.get_module_record::<Value>("model_connection", id).storage_err()?.as_ref()) } else { Ok(()) }
}

/// An endpoint that a person added by hand is one document with its models.
fn switch_manual(store: &Store, id: &str, models: Option<&[String]>, on: bool) -> Outcome<()> {
    let current = crate::web_api::build_model_profiles_response(store);
    let rows = current.arr_any(&["profiles"]).into_iter().flatten()
        .filter(|row| row["provider"] == "openai-compatible" && row["connectionId"].is_null());
    let mut revisions = serde_json::Map::new();
    let mut endpoints: Vec<Value> = Vec::new();
    let models = plain(models, id);
    let mut missing: HashSet<&str> = models.iter().flatten().map(String::as_str).collect();
    let mut found = false;
    for row in rows {
        let source = &row["endpoint"];
        let here = source["id"] == id;
        let model = row.str_or(&["modelName"], "");
        let wakes = here && on && models.is_some() && source["enabled"] == false;
        revisions.insert(row.str_or(&["id"], "").to_owned(), row["revision"].clone());
        if endpoints.last().is_none_or(|last| last["id"] != source["id"]) {
            endpoints.push(json!({
                "id": source["id"], "name": source["name"], "baseURL": source["baseURL"], "wireProtocol": source["wireProtocol"],
                "enabled": if wakes || (here && models.is_none()) { json!(on) } else { source["enabled"].clone() }, "models": [],
            }));
        }
        found |= here;
        let chosen = here && models.as_ref().is_some_and(|names| names.iter().any(|name| name == model));
        if chosen { missing.remove(model); }
        let mut parameters = serde_json::Map::new();
        for (name, ..) in profiles::OWNED_PARAMETERS {
            if let Some(value) = row["parameters"].get(name) { parameters.insert(name.into(), value.clone()); }
        }
        let entry = json!({
            "id": row["id"], "modelName": model, "displayName": row.str_non_empty(&["displayName"]).unwrap_or(model),
            "enabled": if chosen { json!(on) } else if wakes { json!(false) } else { row["enabled"].clone() }, "priority": row["priority"], "capabilities": row["capabilities"],
            "executionCapabilities": row["executionCapabilities"], "reasoning": row["reasoning"], "parameters": parameters,
        });
        if let Some(list) = endpoints.last_mut().and_then(|last| last["models"].as_array_mut()) { list.push(entry); }
    }
    if !found { return Err(("not_found", format!("model connection '{id}' has no models"))); }
    if let Some(name) = missing.into_iter().next() { return Err(("not_found", format!("model '{name}' not found"))); }
    let request = json!({"expectedRevisions": revisions, "endpoints": endpoints});
    remote::replace_remote_catalog(store, &request).map(drop).map_err(|(status, body)| {
        let code = match status { 409 => "conflict", 500 => "storage_error", _ => "invalid_argument" };
        (code, body.str_or(&["error"], code).to_owned())
    })
}

/// The chat model that new conversations use, as a client can show it.
fn default_model(store: &Store) -> Value {
    routing::default_choice(store, &load_active_config(store))
        .map_or(Value::Null, |choice| json!({"connection_id": choice.connection, "model_id": choice.model}))
}

/// Turning off the default model must not leave new conversations without one. The next
/// model of the same connection comes first, because that is the account the person chose.
fn settle_default(store: &Store, id: &str, wanted: Option<&str>) -> Outcome<()> {
    let cfg = load_active_config(store);
    let next = match wanted {
        Some(model) => match Some(DefaultModelSelection { connection: id.to_owned(), model: model.to_owned() }).filter(|choice| routing::is_usable(store, &cfg, choice)) {
            Some(choice) => Some(choice),
            None => return Ok(()),
        },
        None if cfg.llm.default_model.as_ref().is_some_and(|choice| routing::is_usable(store, &cfg, choice)) => return pin_default(store, cfg.llm.default_model.as_ref()),
        None => {
            let mut rows = rows(store);
            rows.retain(|row| remote::active_chat_profile(row) && row["only_media"] != true && !row.str_or(&["modelName"], "").contains("embed"));
            rows.sort_by_key(|row| (row["endpoint"]["id"] != id, -row["priority"].as_i64().unwrap_or(50),
                row["endpoint"]["order"].as_i64().unwrap_or(0), row["order"].as_i64().unwrap_or(0)));
            rows.iter().map(|row| DefaultModelSelection { connection: row["endpoint"].str_or(&["id"], "").to_owned(), model: row.str_or(&["modelName"], "").to_owned() })
                .find(|choice| routing::is_usable(store, &cfg, choice))
        }
    };
    if json!(cfg.llm.default_model) != json!(next) {
        let mut edit = super::edit::ModelConfigEdit::load(store, id)?;
        edit.cfg.llm.default_model = next.clone();
        edit.commit(store, false, None)?;
    }
    pin_default(store, next.as_ref())
}

/// A native client may have saved the default under its own name for the model. Both
/// names must mean the same one; without a known name it follows the shared default.
pub(crate) fn pin_default(store: &Store, choice: Option<&DefaultModelSelection>) -> Outcome<()> {
    let Some(pinned) = pinned_profile(store) else { return Ok(()) };
    let name = choice.and_then(|choice| profile_name(store, choice));
    if name.as_deref() == Some(pinned.as_str()) { return Ok(()); }
    save_pinned(store, name.as_deref())
}

fn pinned_profile(store: &Store) -> Option<String> {
    use crate::product_settings::{chat_default_model, ChatDefaultModelSelection};
    match chat_default_model(store) { Ok(ChatDefaultModelSelection::Profile(name)) => Some(name), _ => None }
}

/// What a native client calls this model.
fn profile_name(store: &Store, choice: &DefaultModelSelection) -> Option<String> {
    if chatgpt_plan::is_plan_reference(&choice.connection) { return Some(format!("{}/{}", choice.connection, choice.model)); }
    let name = crate::conversation_model::Selections::default().native_id(store, &format!("{}:{}", choice.connection, choice.model));
    crate::conversation_model::profile_route(store, &name).map(|_| name)
}

fn save_pinned(store: &Store, name: Option<&str>) -> Outcome<()> {
    let selection = name.map_or_else(|| json!({"kind": "automatic"}), |name| json!({"kind": "profile", "profile_id": name}));
    let value = json!({"version": 1, "selection": selection});
    let text = value.to_string();
    crate::product_settings::write(store, "chat.default_model", Some((value, text)), None, false, nola_types::now_ms()).map(drop)
}
