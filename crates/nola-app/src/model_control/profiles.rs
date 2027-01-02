// SPDX-License-Identifier: AGPL-3.0-only
//! Native model profiles. Web endpoint drafts have a different owner and schema.
use super::connections::{build_connection_snapshot, configured_connection_record, normalize_chatgpt_connection_name, normalize_wire_protocol};
use crate::conversation_model::{clear_level, read_level, write_level};
use crate::json_args::{pick_i64, pick_str_non_empty, JsonValueExt, StorageErrExt};
use crate::model_catalog::{ProfileIndex, wire_protocol};
use nola_store::{Store, StoreTx, StoreError};
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

type Outcome<T> = Result<T, (&'static str, String)>;

fn invalid(message: &str) -> (&'static str, String) {
    ("invalid_argument", message.into())
}

fn live(row: &Value) -> bool {
    row["deleted_at_ms"].is_null()
}

fn normalize_names(value: &mut Value, fields: &[&str]) -> bool {
    let mut changed = false;
    for field in fields {
        if let Some(raw) = value[*field].as_str() {
            let name = normalize_chatgpt_connection_name(raw);
            if name != raw {
                value[*field] = json!(name);
                changed = true;
            }
        }
    }
    changed
}

fn project(row: &mut Value, connections: &HashMap<&str, ProfileIndex<'_>>) {
    let fields = ["display_name", "displayName", "connection_name", "connectionName"];
    normalize_names(row, &fields);
    let mut source = source(row);
    if !source.is_object() { return; }
    let mut changed = normalize_names(&mut source, &fields);
    if let Some(endpoint) = source.get_mut("endpoint") {
        changed |= normalize_names(endpoint, &["name"]);
    }
    if let Some(index) = source.str_non_empty(&["connectionID"]).and_then(|id| connections.get(id)) {
        let conn = index.connection;
        let catalog = index.resolve(row.str_or(&["model_name"], ""), source.str_or(&["wireProtocol"], "chat_completions"));
        let updated = row.i64_any(&["updated_at_ms"]).unwrap_or(0);
        let newer = conn.i64_any(&["updated_at_ms"]).unwrap_or(0) > updated
            || conn["catalog"].i64_any(&["observed_at_ms"]).unwrap_or(0) > updated;
        if !catalog.entry.is_null() {
            // Fill in what neither the user nor the catalog entry has set.
            let filled = catalog.parameters(row["parameters_json"].as_str());
            if row["parameters_json"] != filled { row["parameters_json"] = json!(filled); }
        }
        if !catalog.entry.is_null() && (newer || (catalog.reasoning.is_some() && source["reasoning"].is_null())) {
            catalog.apply(source.as_object_mut().unwrap());
            changed = true;
        }
    }
    if changed { row["source_json"] = json!(source.to_string()); }
}

fn connections(records: &[Value]) -> HashMap<&str, ProfileIndex<'_>> {
    records.iter().filter_map(|c| Some((c.str_non_empty(&["id"])?, ProfileIndex::new(c)))).collect()
}

pub(crate) fn get(store: &Store, id: &str) -> Outcome<Value> {
    let Some(mut row) = store.get_module_record::<Value>("model", id).storage_err()?.filter(live)
        else { return Ok(Value::Null) };
    let conn = match source(&row).str_non_empty(&["connectionID"]) {
        Some(key) => store.get_module_record::<Value>("model_connection", key).storage_err()?,
        None => None,
    };
    move_parameters_to_catalog(store)?;
    Catalog::load(store)?.overlay(&mut row);
    project(&mut row, &connections(conn.as_slice()));
    Ok(row)
}

/// Limits and sampling of a connected model belong to its entry in the
/// configured catalog. Web, Bots, native profiles and Core runs all read them
/// there. A native row only holds what the catalog has no field for.
pub(crate) const OWNED_PARAMETERS: [(&str, &str, Accepts); 10] = [
    ("maxContextLength", "context_window", Accepts::From(512)),
    ("compactThresholdTokens", "compact_threshold_tokens", Accepts::From(1024)),
    ("maxOutputTokens", "max_output_tokens", Accepts::From(1)),
    ("temperature", "temperature", Accepts::Number),
    ("topP", "top_p", Accepts::Number),
    ("topK", "top_k", Accepts::From(1)),
    ("presencePenalty", "presence_penalty", Accepts::Number),
    ("frequencyPenalty", "frequency_penalty", Accepts::Number),
    ("seed", "seed", Accepts::Integer),
    ("stopSequences", "stop_sequences", Accepts::Text),
];

pub(crate) enum Accepts { From(u64), Number, Integer, Text }

impl Accepts {
    fn value(&self, v: &Value) -> bool {
        match self {
            Self::From(min) => v.as_u64().is_some_and(|n| n >= *min),
            Self::Number => v.is_number(),
            Self::Integer => v.is_i64(),
            Self::Text => v.as_str().is_some_and(|text| !text.is_empty()),
        }
    }
}

fn budgets(entry: &Value) -> Option<[u64; 3]> { serde_json::from_value(entry["thinking_budgets"].clone()).ok() }

const PARAMETERS_MOVED: &str = "model_parameters_in_catalog";
const WEB_PROFILES: &str = "web_model_profiles";

/// The configured catalog as it is stored, without resolved credentials.
struct Catalog(Option<Value>);

impl Catalog {
    fn read(tx: &StoreTx<'_>) -> Result<Self, StoreError> { Ok(Self(tx.get_kv(crate::config::KV_APPLIED_CONFIG)?)) }
    fn load(store: &Store) -> Outcome<Self> { Ok(Self(store.get_kv(crate::config::KV_APPLIED_CONFIG).storage_err()?)) }

    fn entry(&self, connection: &str, model: &str) -> Option<&Value> {
        self.0.as_ref()?.pointer("/llm/connections")?.as_array()?.iter().find(|c| c["id"] == connection)?
            ["models"].as_array()?.iter().find(|m| m["id"] == model)
    }

    fn entry_mut(&mut self, connection: &str, model: &str) -> Option<&mut serde_json::Map<String, Value>> {
        self.0.as_mut()?.pointer_mut("/llm/connections")?.as_array_mut()?.iter_mut().find(|c| c["id"] == connection)?
            ["models"].as_array_mut()?.iter_mut().find(|m| m["id"] == model)?.as_object_mut()
    }

    /// Show the catalog values in a native row.
    fn overlay(&self, row: &mut Value) {
        let src = source(row);
        let Some(entry) = src.str_non_empty(&["connectionID"]).and_then(|c| self.entry(c, row.str_or(&["model_name"], ""))) else { return };
        let Some(mut params) = native_parameters(row) else { return };
        for (camel, snake, _) in OWNED_PARAMETERS {
            params.remove(camel);
            params.remove(snake);
            if let Some(value) = entry.get(snake).filter(|v| !v.is_null()) { params.insert(camel.into(), value.clone()); }
        }
        clear_level(&mut params);
        if let Some(level) = entry["reasoning_effort"].as_str() { write_level(&mut params, level, budgets(entry)); }
        set_native_parameters(row, params);
    }

    /// Move the owned values of an edited native row into the catalog.
    fn absorb(&mut self, row: &mut Value) -> Option<String> {
        let connection = source(row).str_non_empty(&["connectionID"])?.to_owned();
        let model = row.str_or(&["model_name"], "").to_owned();
        let mut params = native_parameters(row)?;
        let entry = self.entry_mut(&connection, &model)?;
        let mut changed = false;
        for (camel, snake, accepts) in OWNED_PARAMETERS {
            let given = params.remove(camel);
            let next = given.or(params.remove(snake)).filter(|v| accepts.value(v)).unwrap_or(Value::Null);
            if entry.get(snake).unwrap_or(&Value::Null) == &next { continue; }
            entry.insert(snake.into(), next);
            changed = true;
        }
        let params = Value::Object(params);
        // A client that says nothing about thinking leaves it as it is.
        if let Some(level) = read_level(&params, || serde_json::from_value(entry.get("thinking_budgets")?.clone()).ok()) {
            let next = json!(level);
            if entry.get("reasoning_effort").unwrap_or(&Value::Null) != &next {
                entry.insert("reasoning_effort".into(), next);
                changed = true;
            }
        }
        let Value::Object(mut params) = params else { return None };
        clear_level(&mut params);
        set_native_parameters(row, params);
        changed.then_some(connection)
    }
}

fn declaration(row: &Value) -> Value {
    crate::model_catalog::normalize_execution_capabilities(Some(&source(row)["executionCapabilities"]), row.str_or(&["model_name"], ""))
}

/// What a phone declares about a connected model counts for the connection, like
/// a declaration from the test page. In the row alone only that phone would follow it.
fn keep_declaration(tx: &StoreTx<'_>, row: &Value) -> Result<bool, StoreError> {
    let src = source(row);
    let (Some(id), true) = (row.str_non_empty(&["id"]), src["executionCapabilities"].is_object()) else { return Ok(false) };
    let Some(connection) = src.str_non_empty(&["connectionID"]) else { return Ok(false) };
    if !tx.get_module_record::<Value>("model", id)?.is_some_and(|before| live(&before) && declaration(&before) != declaration(row)) { return Ok(false); }
    declare(tx, connection, row, now_ms())?;
    Ok(true)
}

fn declare(tx: &StoreTx<'_>, connection: &str, row: &Value, ts: i64) -> Result<(), StoreError> {
    let protocol = source(row).str_or(&["wireProtocol"], "chat_completions").to_owned();
    let mut record = tx.get_module_record::<Value>("model_connection", connection)?;
    let mut rows = match &mut record {
        Some(record) => record["capability_assessments"].as_array_mut().map(std::mem::take).unwrap_or_default(),
        None => tx.get_module_record::<Vec<Value>>("model_assessments", connection)?.unwrap_or_default(),
    };
    crate::model_catalog::set_assessment(&mut rows, row.str_or(&["model_name"], ""), &protocol, "user_override", declaration(row));
    match record {
        Some(mut record) => {
            record["capability_assessments"] = json!(rows);
            record["updated_at_ms"] = json!(ts);
            tx.put_module_record("model_connection", connection, &record)
        }
        None => tx.put_module_record("model_assessments", connection, &rows),
    }
}

const DECLARATIONS_SHARED: &str = "model_declarations_shared";

/// Native rows did not get what the Web form declares about a model, and kept what
/// a phone declared to themselves. Bring both together once.
pub(crate) fn share_declarations(store: &Store) -> Outcome<()> {
    if store.get_kv(DECLARATIONS_SHARED).storage_err()?.is_some() { return Ok(()); }
    let cfg = crate::config::load_active_config(store);
    let managed: HashSet<String> = store.with_write_tx(|tx| tx.list_module_record_ids("model_connection")).storage_err()?.into_iter().collect();
    let rows = store.list_module_records::<Value>("model").storage_err()?;
    for conn in cfg.llm.connections.iter().filter(|c| !managed.contains(&c.id)) {
        if store.get_kv(&format!("model_conn_selections:{}", conn.id)).storage_err()?.is_none() { continue; }
        store.with_write_tx(|tx| {
            let said = tx.get_module_record::<Vec<Value>>("model_assessments", &conn.id)?.unwrap_or_default();
            for row in rows.iter().filter(|row| live(row) && source(row)["connectionID"] == conn.id.as_str()) {
                let name = row.str_or(&["model_name"], "");
                let declared = conn.models.iter().any(|m| m.id == name && m.capabilities.is_some())
                    || said.iter().any(|a| a["model_id"] == name && a["user_override"].is_object());
                let guessed = crate::model_catalog::normalize_execution_capabilities(None, name);
                if !declared && ["toolCalls", "imageInput", "reasoning", "samplingParameters"].iter().any(|key| declaration(row)[*key] != guessed[*key]) {
                    declare(tx, &conn.id, row, now_ms())?;
                }
            }
            Ok(())
        }).storage_err()?;
        refresh(store, &super::connections::config_connection_to_canonical_record(store, &cfg, conn), now_ms())?;
    }
    store.set_kv(DECLARATIONS_SHARED, &json!(1)).storage_err()
}

fn native_parameters(row: &Value) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_str(row.str_non_empty(&["parameters_json"]).unwrap_or("{}")) {
        Ok(Value::Object(params)) => Some(params),
        _ => None,
    }
}

fn set_native_parameters(row: &mut Value, params: serde_json::Map<String, Value>) {
    let params = Value::Object(params);
    row["parameters_json"] = json!(params.to_string());
    if row.get("parameters").is_some() { row["parameters"] = params; }
}

/// Native rows kept their own copy of these values before the catalog owned
/// them. Keep what the user set there: only an endpoint saved from Web, or a
/// row the user never filled in, already has its current value in the catalog.
/// The second step takes what only the saved Web form knew, so no run could follow it.
/// The third takes the thinking level that a native client had set for the model itself.
pub(crate) fn move_parameters_to_catalog(store: &Store) -> Outcome<()> {
    if store.get_kv(PARAMETERS_MOVED).storage_err()?.is_some_and(|step| step == 3) { return Ok(()); }
    store.with_write_tx(|tx| {
        let mut catalog = Catalog::read(tx)?;
        let web = tx.get_kv(WEB_PROFILES)?.unwrap_or(Value::Null);
        let mut touched = HashSet::new();
        for profile in web.as_array().into_iter().flatten() {
            let Some(connection) = profile["endpoint"].str_non_empty(&["id"]) else { continue };
            let Some(model) = profile.str_non_empty(&["modelName", "model_name"]) else { continue };
            let Some(entry) = catalog.entry_mut(connection, model) else { continue };
            let Ok(Value::Object(saved)) = serde_json::to_value(super::remote::catalog_entry(profile, model)) else { continue };
            for field in ["presence_penalty", "frequency_penalty", "seed", "stop_sequences", "reasoning_effort",
                "thinking_budgets", "chat_output_token_field", "sampling_requires_no_reasoning"] {
                let Some(value) = saved.get(field).filter(|v| !v.is_null()) else { continue };
                if entry.get(field) == Some(value) { continue; }
                // Another client may have chosen a level since. Only a name that no provider knows is replaced.
                if field == "reasoning_effort" && !matches!(entry[field].as_str(), Some("concise" | "balanced" | "detailed")) { continue; }
                entry.insert(field.into(), value.clone());
                touched.insert(connection.to_owned());
            }
        }
        for mut row in tx.list_module_records::<Value>("model")?.into_iter().filter(live) {
            let connection = source(&row).str_or(&["connectionID"], "").to_owned();
            let Some(entry) = catalog.entry(&connection, row.str_or(&["model_name"], "")).cloned() else { continue };
            let from_web = web.as_array().is_some_and(|items| items.iter()
                .any(|p| p["endpoint"]["id"] == connection && p.str_any(&["modelName", "model_name"]) == row["model_name"].as_str()));
            let Some(mut params) = native_parameters(&row) else { continue };
            for (camel, snake, _) in OWNED_PARAMETERS {
                let current = entry.get(snake).filter(|v| !v.is_null());
                if let Some(value) = current.filter(|_| from_web || !(params.contains_key(camel) || params.contains_key(snake))) {
                    params.remove(snake);
                    params.insert(camel.into(), value.clone());
                }
            }
            if entry["reasoning_effort"].is_string() { write_level(&mut params, entry["reasoning_effort"].as_str().unwrap_or_default(), budgets(&entry)); }
            set_native_parameters(&mut row, params);
            touched.extend(catalog.absorb(&mut row));
        }
        if let (false, Some(config)) = (touched.is_empty(), &catalog.0) { tx.set_kv(crate::config::KV_APPLIED_CONFIG, config)?; }
        tx.set_kv(PARAMETERS_MOVED, &json!(3))
    }).storage_err()?;
    crate::web_api::invalidate_read_caches(store.instance_id());
    Ok(())
}

/// A native editor must notice that Web changed the values it is showing.
pub(super) fn touch_profiles(tx: &StoreTx<'_>, connection: &str, models: &[String], ts: i64) -> Result<(), StoreError> {
    if models.is_empty() { return Ok(()); }
    for mut row in tx.list_module_records::<Value>("model")? {
        if live(&row) && source(&row)["connectionID"] == connection && models.iter().any(|m| row["model_name"] == *m) {
            write_changed(tx, &mut row, ts)?;
        }
    }
    Ok(())
}

/// A connection saved from Web or a config file has no native rows until a
/// native client configures it. The native picker would then miss models that
/// Web already uses on the same Core, so take them over with the same operation.
fn adopt_configured_connections(store: &Store) -> Outcome<()> {
    let cfg = crate::config::load_active_config(store);
    for conn in cfg.llm.connections.iter().filter(|c| !c.id.starts_with("local:") && !c.models.is_empty()) {
        if store.get_kv(&format!("model_conn_selections:{}", conn.id)).storage_err()?.is_some()
            || store.get_module_record::<Value>("model_connection", &conn.id).storage_err()?.is_some() { continue; }
        // A concurrent edit wins; the next read takes over what it saved.
        if let Err((code, message)) = configure(store, &json!({"connection_id":conn.id}), &Value::Null, false) {
            eprintln!("[Nola] models of connection {} are not yet available to native clients: {code}: {message}", conn.id);
        }
    }
    Ok(())
}

/// An address that a native client saved with its models. It is a connection to the person, but it
/// has no record of its own: its models name it.
pub(crate) struct NativeEndpoint { pub id: String, pub name: String, pub address: String, pub protocol: String, pub models: Vec<String> }

pub(crate) fn native_endpoints(store: &Store) -> Outcome<Vec<NativeEndpoint>> {
    let mut found: Vec<NativeEndpoint> = Vec::new();
    for row in store.list_module_records::<Value>("model").storage_err()?.iter().filter(|row| live(row) && row["runtime"] == "remote") {
        let source = source(row);
        let Some(address) = source.str_non_empty(&["baseURL"]).filter(|_| source.str_non_empty(&["connectionID"]).is_none()) else { continue };
        let id = source.str_non_empty(&["endpointID"]).unwrap_or(address);
        let model = row.str_or(&["model_name"], "").to_owned();
        match found.iter_mut().find(|item| item.id == id) {
            Some(item) => item.models.push(model),
            None => found.push(NativeEndpoint {
                id: id.to_owned(), name: source.str_non_empty(&["endpointName"]).unwrap_or(address).to_owned(), address: address.to_owned(),
                protocol: source.str_or(&["wireProtocol"], "chat_completions").to_owned(), models: vec![model],
            }),
        }
    }
    Ok(found)
}

pub(crate) fn list(store: &Store, allow_web: bool) -> Outcome<Value> {
    if !allow_web { adopt_configured_connections(store)?; }
    move_parameters_to_catalog(store)?;
    let mut items = store.list_module_records::<Value>("model").storage_err()?;
    if allow_web && items.is_empty() {
        items = crate::web_api::build_model_profiles_response(store)["profiles"].as_array_mut()
            .map(std::mem::take).unwrap_or_default();
    } else if !items.is_empty() {
        items.retain(live);
        let records = store.list_module_records::<Value>("model_connection").storage_err()?;
        // An earlier version left the models of a connection on when the connection was turned off.
        for conn in records.iter().filter(|conn| conn["enabled"] == false) {
            let count = items.len();
            items.retain(|row| source(row)["connectionID"] != conn["id"]);
            if items.len() < count { refresh(store, conn, now_ms())?; }
        }
        let index = connections(&records);
        let catalog = Catalog::load(store)?;
        for row in &mut items {
            catalog.overlay(row);
            project(row, &index);
            let (model, flags) = (row.str_or(&["model_name"], "").to_owned(), source(row)["executionCapabilities"].take());
            crate::model_catalog::mark_only_media(row, &model, &flags);
        }
    }
    Ok(json!({"kind":"model","items":items,"profiles":items}))
}

/// A device keeps only the models that it can use. The page with the switches also needs
/// those that were turned off, as long as their connection still has them.
pub(crate) fn list_with_off(store: &Store) -> Outcome<Value> {
    let mut listed = list(store, false)?;
    let rows = store.list_module_records::<Value>("model").storage_err()?;
    // A switch must not move a model in the list.
    let place: HashMap<String, usize> = rows.iter().enumerate().filter_map(|(at, row)| Some((row["id"].as_str()?.to_owned(), at))).collect();
    let mut off: Vec<Value> = rows.into_iter().filter(|row| !live(row) && row["turned_off"] == true).collect();
    if off.is_empty() { return Ok(listed); }
    let all = crate::web_api::build_model_profiles_response(store);
    let known: HashSet<(&str, &str)> = all.arr_any(&["profiles"]).into_iter().flatten()
        .map(|row| (row["endpoint"].str_or(&["id"], ""), row.str_or(&["modelName"], ""))).collect();
    off.retain(|row| known.contains(&(source(row).str_or(&["connectionID"], ""), row.str_or(&["model_name"], ""))));
    for row in &mut off { row["deleted_at_ms"] = Value::Null; }
    for key in ["items", "profiles"] {
        let Some(rows) = listed[key].as_array_mut() else { continue };
        rows.extend(off.iter().cloned());
        rows.sort_by_key(|row| row["id"].as_str().and_then(|id| place.get(id)).copied());
    }
    Ok(listed)
}

pub(super) fn source(row: &Value) -> Value {
    row["source_json"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null)
}

fn revision(row: &Value) -> u64 {
    row["revision"].as_u64().unwrap_or(0)
}

fn check_revision(id: &str, row: &Value, expected: &Value) -> Outcome<()> {
    let actual = revision(row);
    if expected.as_u64() != Some(actual) {
        return Err(("revision_conflict", json!({"scope_id":format!("model_profile:{id}"),
            "expected_revision":expected,"actual_revision":actual}).to_string()));
    }
    Ok(())
}

fn stamp(row: &mut Value, id: &str, previous: u64, ts: i64) -> Outcome<()> {
    let next = previous.checked_add(1).ok_or(("revision_conflict", "model revision exhausted".into()))?;
    row["id"] = json!(id);
    row["revision"] = json!(next);
    row["updated_at_ms"] = json!(ts);
    Ok(())
}

fn parameters(input: &Value, payload: &Value) -> Outcome<(Value, String)> {
    let raw = input.get("parameters_json").or_else(|| payload.get("parameters_json"))
        .or_else(|| input.get("parameters"));
    let params = match raw {
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|_| invalid("invalid parameters_json"))?,
        Some(value) => value.clone(),
        None => {
            let mut values = json!({});
            for field in ["temperature", "top_p", "topP", "top_k", "topK", "max_output_tokens",
                "maxOutputTokens", "context_window", "maxContextLength", "compact_threshold_tokens",
                "compactThresholdTokens", "reasoning_effort"] {
                if let Some(value) = input.get(field) { values[field] = value.clone(); }
            }
            values
        }
    };
    if !params.is_object() { return Err(invalid("parameters must be an object")); }
    let text = raw.and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| params.to_string());
    Ok((params, text))
}

#[derive(Default)]
struct Changes {
    writes: Vec<Value>,
    deselected: Vec<Value>,
    removals: Vec<String>,
    routes: HashMap<String, HashSet<String>>,
}

#[derive(PartialEq)]
struct Owner {
    connection: String,
    model: String,
    protocol: &'static str,
    endpoint_enabled: bool,
}

fn linked_model(row: &Value) -> Option<Owner> {
    if !live(row) || row["enabled"] == false { return None; }
    let src = source(row);
    if src["modelEnabled"] == false { return None; }
    Some(Owner {
        connection: src.str_non_empty(&["connectionID"])?.to_owned(),
        model: row.str_non_empty(&["model_name"])?.to_owned(),
        protocol: wire_protocol(src.str_or(&["wireProtocol"], "chat_completions")),
        endpoint_enabled: src["endpointEnabled"] != false,
    })
}

impl Changes {
    fn track(&mut self, old: &Value, next: &Value) {
        let before = linked_model(old);
        let after = linked_model(next);
        if before == after { return; }
        for owner in before.into_iter().chain(after) {
            self.routes.entry(owner.connection).or_default().insert(owner.model);
        }
    }

    fn replace(&mut self, tx: &StoreTx<'_>, payload: &Value, ts: i64) -> Outcome<Value> {
        let rows = payload["profiles"].as_array().ok_or_else(|| invalid("missing profiles"))?;
        let expected = payload["expected_revisions"].as_object().ok_or_else(|| invalid("missing expected_revisions"))?;
        let matches = |row: &Value| ["provider", "runtime"].iter().all(|key|
            payload.str_non_empty(&[*key]).is_some_and(|scope| row[*key] == scope));
        if payload.str_non_empty(&["provider"]).is_none() || payload.str_non_empty(&["runtime"]).is_none() {
            return Err(invalid("missing profile scope"));
        }
        let mut existing = HashMap::new();
        let catalog = Catalog::read(tx).storage_err()?;
        for mut row in tx.list_module_records::<Value>("model").storage_err()? {
            catalog.overlay(&mut row);
            let id = row.str_non_empty(&["id"]).ok_or_else(|| invalid("missing stored profile id"))?;
            if live(&row) && matches(&row) {
                check_revision(id, &row, expected.get(id).unwrap_or(&Value::Null))?;
            }
            existing.insert(id.to_owned(), row);
        }
        for (id, rev) in expected {
            let old = existing.get(id).filter(|r| live(r) && matches(r)).unwrap_or(&Value::Null);
            check_revision(id, old, rev)?;
        }
        let mut saved = Vec::with_capacity(rows.len());
        let mut seen = HashSet::new();
        for row in rows {
            let id = row.str_non_empty(&["id"]).ok_or_else(|| invalid("missing profile id"))?;
            if !seen.insert(id) || !matches(row) || !live(row) { return Err(invalid("invalid profile or scope")); }
            let old = existing.remove(id).unwrap_or(Value::Null);
            let resurrecting = !old.is_null() && !live(&old);
            if !old.is_null() && live(&old) && !matches(&old) {
                return Err(("conflict", format!("profile '{id}' already belongs to another scope")));
            }
            parameters(row, row)?;
            if !old.is_null() && live(&old) && ["display_name", "model_name", "source_json", "parameters_json", "selected", "enabled"]
                .iter().all(|field| old[*field] == row[*field])
            {
                saved.push(old);
                continue;
            }
            let mut next = row.clone();
            next["deleted_at_ms"] = Value::Null;
            next["created_at_ms"] = json!(if resurrecting { ts } else { pick_i64(&[&old, row], &["created_at_ms"]).unwrap_or(ts) });
            stamp(&mut next, id, revision(&old), ts)?;
            self.track(&old, &next);
            self.writes.push(next.clone());
            saved.push(next);
        }
        for (id, row) in existing.into_iter().filter(|(_, row)| live(row) && matches(row)) {
            self.track(&row, &Value::Null);
            self.removals.push(id);
        }
        Ok(json!({"ok":true,"count":saved.len(),"profiles":saved}))
    }

    fn prepare(&mut self, tx: &StoreTx<'_>, op: &str, payload: &Value, args: &Value) -> Outcome<Value> {
        let input = payload.get("input").unwrap_or(payload);
        let ts = pick_i64(&[input, payload], &["updated_at_ms"]).unwrap_or_else(now_ms);
        if op == "replace_profiles" { return self.replace(tx, payload, ts); }
        let record = input.val_any(&["profile", "record"]).unwrap_or(input);
        let upsert = op == "upsert_profile";
        let delete = matches!(op, "delete" | "delete_profile");
        let reset = op == "reset_parameters";
        let multiple = reset && payload.get("profile_ids").or_else(|| input.get("profile_ids")).is_some();
        let ids = if multiple {
            let values = input.get("profile_ids").unwrap_or(&payload["profile_ids"]).as_array()
                .ok_or_else(|| invalid("invalid profile_ids"))?;
            let mut seen = HashSet::new();
            values.iter().map(|v| v.as_str().filter(|s| !s.trim().is_empty() && seen.insert(*s))
                .map(str::to_owned).ok_or_else(|| invalid("empty or duplicate profile id"))).collect::<Outcome<Vec<_>>>()?
        } else {
            let id = pick_str_non_empty(&[record, input, payload, args], &["id", "profile_id"]);
            if id.is_none() && !upsert { return Err(invalid("missing id")); }
            vec![id.map(str::to_owned).unwrap_or_else(new_id)]
        };
        let expected = args.get("__envelope_expected_revision")
            .or_else(|| payload.get("expected_revision")).or_else(|| input.get("expected_revision"));
        let params = (!delete).then(|| parameters(record, payload)).transpose()?;
        for id in &ids {
            let old = tx.get_module_record::<Value>("model", id).storage_err()?.unwrap_or(Value::Null);
            let resurrecting = upsert && !old.is_null() && !live(&old);
            if !multiple {
                if let Some(rev) = expected {
                    // `get()`/`list()` omit soft-deleted tombstones, so a client re-creating a
                    // previously deleted profile legitimately passes `expected_revision = 0`.
                    if !(resurrecting && rev.as_u64() == Some(0)) {
                        check_revision(id, &old, rev)?;
                    }
                }
            }
            // A person also deletes a model that is turned off.
            if delete && old["turned_off"] == true {
                let mut row = old.clone();
                row["turned_off"] = json!(false);
                stamp(&mut row, id, revision(&old), ts)?;
                self.writes.push(row);
                return Ok(json!(true));
            }
            if delete && (old.is_null() || !live(&old)) { return Ok(json!(false)); }
            if !live(&old) && !resurrecting { return Err(("conflict", format!("model profile '{id}' was deleted"))); }
            if reset && old.is_null() { return Err(("not_found", format!("model profile '{id}' not found"))); }
            if upsert && live(&old) && old["provider"].as_str().is_some_and(|p| record["provider"] != p) {
                return Err(("conflict", format!("cannot change provider of '{id}'")));
            }
            let mut row = if upsert || old.is_null() { record.clone() } else { old.clone() };
            let obj = row.as_object_mut().ok_or_else(|| invalid("invalid profile"))?;
            if delete {
                obj.insert("deleted_at_ms".into(), json!(payload["deleted_at_ms"].as_i64().unwrap_or(ts)));
                obj.insert("selected".into(), json!(false));
                obj.insert("enabled".into(), json!(false));
            } else {
                if resurrecting {
                    obj.insert("deleted_at_ms".into(), Value::Null);
                }
                obj.insert("created_at_ms".into(), json!(if resurrecting { ts } else { pick_i64(&[&old, record], &["created_at_ms"]).unwrap_or(ts) }));
                obj.entry("display_name").or_insert(json!(id));
                obj.entry("model_name").or_insert(json!(id));
                obj.entry("provider").or_insert(json!("local"));
                obj.entry("runtime").or_insert(json!("mlx"));
                obj.entry("source_json").or_insert(json!("{}"));
                obj.entry("selected").or_insert(json!(false));
                obj.entry("enabled").or_insert(json!(true));
                if let Some((value, text)) = &params {
                    obj.insert("parameters".into(), value.clone());
                    obj.insert("parameters_json".into(), json!(text));
                }
            }
            stamp(&mut row, id, revision(&old), ts)?;
            self.track(&old, &row);
            if upsert && row["selected"] == true {
                for mut other in tx.list_module_records::<Value>("model").storage_err()? {
                    if !live(&other) || other["selected"] != true || other["id"] == *id { continue; }
                    let oid = other["id"].as_str().ok_or_else(|| invalid("missing profile id"))?.to_owned();
                    other["selected"] = json!(false);
                    let previous = revision(&other);
                    stamp(&mut other, &oid, previous, ts)?;
                    // Only the selection changed. The stored row omits the
                    // catalog parameters and must not clear another account.
                    self.deselected.push(other);
                }
            }
            self.writes.push(row);
        }
        if multiple { return Ok(json!({"ok":true,"profile_ids":ids,"profiles":self.writes})); }
        if delete { return Ok(json!(true)); }
        let row = self.writes.last().ok_or_else(|| invalid("missing profile"))?;
        Ok(json!({"ok":true,"id":row["id"],"revision":row["revision"],"__committed_revision":row["revision"],
            "parameters_json":row["parameters_json"],"profile":row}))
    }
}

/// Validate ownership and revisions under the SQLite writer lock. No writes are
/// issued on domain rejection, and a storage failure rolls the entire batch back.
pub(crate) fn mutate(store: &Store, op: &str, payload: &Value, args: &Value) -> Outcome<Value> {
    move_parameters_to_catalog(store)?;
    let result = store.with_write_tx(|tx| {
        let mut changes = Changes::default();
        let result = changes.prepare(tx, op, payload, args);
        if result.is_ok() {
            let deleted = changes.writes.iter().filter(|row| {
                let src = source(row);
                !live(row) || (src["connectionID"].is_string()
                    && (row["enabled"] == false || src["modelEnabled"] == false || src["endpointEnabled"] == false))
            }).filter_map(|row| row["id"].as_str());
            let removed = changes.removals.iter().map(String::as_str).chain(deleted);
            reset_default(tx, removed, now_ms())?;
            let mut catalog = Catalog::read(tx)?;
            let mut touched = HashSet::new();
            for row in changes.writes.iter_mut().filter(|row| live(row) && row["enabled"] != false) {
                touched.extend(catalog.absorb(row));
            }
            for row in changes.writes.iter().filter(|row| live(row)) {
                if keep_declaration(tx, row)? { touched.extend(source(row).str_non_empty(&["connectionID"]).map(str::to_owned)); }
            }
            for id in changes.removals { tx.delete_module_record("model", &id)?; }
            for row in changes.deselected.into_iter().chain(changes.writes) {
                let id = row.str_non_empty(&["id"]).ok_or_else(|| StoreError::Other("missing profile id".into()))?;
                tx.put_module_record("model", id, &row)?;
            }
            if !changes.routes.is_empty() {
                // Account for all surviving owners, including another protocol or
                // a replacement profile created by this very batch.
                let profiles = tx.list_module_records::<Value>("model")?;
                let owners: Vec<_> = profiles.iter().filter_map(linked_model).collect();
                for (id, names) in changes.routes {
                    if catalog.reconcile(tx, &id, Some((&names, &owners)), now_ms())? { touched.insert(id); }
                }
            }
            if let (false, Some(config)) = (touched.is_empty(), &catalog.0) { tx.set_kv(crate::config::KV_APPLIED_CONFIG, config)?; }
            for connection in &touched { invalidate_web_drafts(tx, connection)?; }
        }
        Ok(result)
    }).storage_err()?;
    if result.is_ok() { crate::web_api::invalidate_read_caches(store.instance_id()); }
    result
}

fn model_key<'a>(raw: &'a str, id: &str, default: &str) -> (&'static str, &'a str) {
    let (proto, model) = super::remote::split_model_key(raw, id);
    (wire_protocol(proto.unwrap_or(default)), model)
}

impl Catalog {
    // Endpoint toggles keep the picker membership. A profile edit changes only
    // the named routes, never the other models of a shared connection.
    fn reconcile(&mut self, tx: &StoreTx<'_>, id: &str, edit: Option<(&HashSet<String>, &[Owner])>, ts: i64)
        -> Result<bool, StoreError>
    {
        let Some(llm) = self.0.as_mut().and_then(|cfg| cfg.get_mut("llm")) else { return Ok(false) };
        let Some(route) = llm["connections"].as_array_mut().and_then(|rows| rows.iter_mut().find(|c| c["id"] == id))
            else { return Ok(false) };
        let protocol = wire_protocol(route.str_or(&["protocol"], "chat_completions"));
        let Some(models) = route["models"].as_array_mut() else { return Ok(false) };
        let mut conn = tx.get_module_record::<Value>("model_connection", id)?;
        let online = conn.as_ref().is_none_or(|c| c["enabled"] != false);
        let key = format!("model_conn_selections:{id}");
        let mut selection = tx.get_kv(&key)?.unwrap_or_else(|| json!({"connection_id":id}));
        let inactive = selection["inactive_models"].as_array_mut().map(std::mem::take).unwrap_or_default();
        let mut keys: Vec<_> = selection["enabled"].as_array().into_iter().flatten()
            .filter_map(Value::as_str).map(str::to_owned).collect();
        if let Some((names, owners)) = edit {
            let catalog: HashSet<_> = models.iter().chain(&inactive).filter_map(|m| m["id"].as_str()).collect();
            let mut remaining: std::collections::BTreeSet<_> = owners.iter()
                .filter(|o| o.connection == id && names.contains(&o.model) && catalog.contains(o.model.as_str())
                    && (!online || o.endpoint_enabled))
                .map(|o| format!("{}:{}", o.protocol, o.model)).collect();
            let count = keys.len();
            keys.retain(|k| {
                let (p, name) = model_key(k, id, protocol);
                !names.contains(name) || remaining.remove(&format!("{p}:{name}"))
            });
            if keys.len() == count && remaining.is_empty() { return Ok(false); }
            keys.extend(remaining);
        } else if !online {
            // A connection saved directly from config can have no picker rows.
            let known: HashSet<_> = keys.iter().map(|k| model_key(k, id, protocol).1.to_owned()).collect();
            for name in models.iter().filter_map(|m| m["id"].as_str()) {
                if !known.contains(name) { keys.push(format!("{protocol}:{name}")); }
            }
        }
        let enabled: HashSet<_> = keys.iter().map(|k| model_key(k, id, protocol).1).collect();
        let applies = |name: &str| edit.is_none_or(|(names, _)| names.contains(name));
        let available = |name: &str| online && enabled.contains(name);
        let inactive = partition_models(models, inactive, |m| m.str_or(&["id"], ""),
            |name, active| if applies(name) { available(name) } else { active });
        let default = &mut llm["default_model"];
        if default["connection"] == id && default["model"].as_str().is_some_and(|n| applies(n) && !available(n)) {
            *default = Value::Null;
        }
        if selection["selected_model_id"].as_str().is_some_and(|s| !online ||
            !keys.iter().any(|k| model_key(k, id, protocol) == model_key(s, id, protocol))) {
            selection["selected_model_id"] = Value::Null;
        }
        let mut rev = revision(conn.as_ref().unwrap_or(&selection));
        if edit.is_some() {
            rev = rev.checked_add(1).ok_or_else(|| StoreError::Other("connection revision exhausted".into()))?;
            if let Some(row) = &mut conn {
                row["revision"] = json!(rev);
                row["updated_at_ms"] = json!(ts);
                tx.put_module_record("model_connection", id, row)?;
            }
        }
        selection["enabled"] = json!(keys);
        selection["inactive_models"] = json!(inactive);
        selection["revision"] = json!(rev);
        selection["updated_at_ms"] = json!(ts);
        tx.set_kv(&key, &selection)?;
        Ok(true)
    }
}

pub(super) fn set_endpoint_availability(tx: &StoreTx<'_>, conn: &Value, ts: i64) -> Result<(), StoreError> {
    let id = conn.str_or(&["id"], "");
    let mut catalog = Catalog::read(tx)?;
    if catalog.reconcile(tx, id, None, ts)? {
        if let Some(cfg) = catalog.0 { tx.set_kv(crate::config::KV_APPLIED_CONFIG, &cfg)?; }
        invalidate_web_drafts(tx, id)?;
    }
    Ok(())
}

fn write_changed(tx: &StoreTx<'_>, row: &mut Value, ts: i64) -> Result<(), StoreError> {
    let next = revision(row).checked_add(1).ok_or_else(|| StoreError::Other("model revision exhausted".into()))?;
    row["revision"] = json!(next);
    row["updated_at_ms"] = json!(ts);
    let id = row.str_non_empty(&["id"]).ok_or_else(|| StoreError::Other("missing model profile id".into()))?;
    tx.put_module_record("model", id, row)
}

/// Switch a model that no connection owns. All its other values stay.
pub(super) fn set_enabled(store: &Store, id: &str, on: bool) -> Outcome<()> {
    store.with_write_tx(|tx| {
        let Some(mut row) = tx.get_module_record::<Value>("model", id)?.filter(live) else { return Ok(()) };
        if row["enabled"] == on { return Ok(()); }
        row["enabled"] = json!(on);
        let mut fields = source(&row);
        if fields.is_object() {
            fields["modelEnabled"] = json!(on);
            row["source_json"] = json!(fields.to_string());
        }
        write_changed(tx, &mut row, now_ms())
    }).storage_err()
}

pub(super) fn remove_connection(tx: &StoreTx<'_>, id: &str, ts: i64) -> Result<usize, StoreError> {
    tx.delete_kv(&format!("model_conn_selections:{id}"))?;
    tx.delete_kv(&format!("model_catalog_refreshed:{id}"))?;
    tx.delete_module_record("model_assessments", id)?;
    let profiles = tx.list_module_records::<Value>("model")?.into_iter()
        .filter(|row| live(row) && source(row)["connectionID"] == id);
    disable_profiles(tx, profiles, ts)
}

fn reset_default<'a>(tx: &StoreTx<'_>, ids: impl Iterator<Item = &'a str>, ts: i64) -> Result<(), StoreError> {
    let ids: Vec<_> = ids.flat_map(|id| [id.to_owned(), format!("configured:{id}")]).collect();
    crate::product_settings::reset_removed_chat_default(tx, ids.iter().map(String::as_str), ts)
}

fn disable_profiles(tx: &StoreTx<'_>, profiles: impl Iterator<Item = Value>, ts: i64) -> Result<usize, StoreError> {
    let mut removed = Vec::new();
    for mut row in profiles {
        row["enabled"] = json!(false);
        row["selected"] = json!(false);
        row["deleted_at_ms"] = json!(ts);
        write_changed(tx, &mut row, ts)?;
        removed.push(row["id"].take());
    }
    reset_default(tx, removed.iter().filter_map(Value::as_str), ts)?;
    Ok(removed.len())
}

/// None refreshes already enabled profiles without changing membership or order. The models of a connection
/// that is off are off too; they come back with it, because the saved choice of the person stays.
pub(crate) fn synchronize(
    tx: &StoreTx<'_>, conn: &Value, enabled: Option<&[String]>, selected: Option<&str>, ts: i64,
) -> Result<(), StoreError> {
    let id = conn.str_non_empty(&["id"]).ok_or_else(|| StoreError::Other("missing connection id".into()))?;
    let default = conn["protocols"][0].as_str().unwrap_or("chat_completions");
    let account = conn.str_non_empty(&["account_id"]);
    let credential = match account {
        Some(key) => tx.get_module_record::<Value>("model_account", key)?
            .and_then(|a| a.str_non_empty(&["credential_ref"]).map(str::to_owned)),
        None => None,
    };
    let mut existing = HashMap::new();
    let mut occupied = HashSet::new();
    let mut keys = Vec::new();
    let online = conn["enabled"] != false;
    let kept = tx.get_kv(&format!("model_conn_selections:{id}"))?.unwrap_or_default();
    let kept: HashSet<_> = kept["enabled"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|raw| model_key(raw, id, default)).collect();
    for row in tx.list_module_records::<Value>("model")? {
        if let Some(pid) = row["id"].as_str() { occupied.insert(pid.to_owned()); }
        let src = source(&row);
        if src["connectionID"] != id { continue; }
        let protocol = wire_protocol(src.str_or(&["wireProtocol"], default));
        let key = src.str_non_empty(&["catalogKey"]).map(str::to_owned)
            .unwrap_or_else(|| format!("{protocol}:{}", row.str_or(&["model_name"], "")));
        let on = if live(&row) { row["enabled"] == true && src["modelEnabled"] != false } else { row["turned_off"] == true && kept.contains(&model_key(&key, id, default)) };
        if enabled.is_none() && online && on {
            keys.push((src["modelOrder"].as_u64().unwrap_or(u64::MAX), key.clone()));
        }
        // Prefer a live alias to a tombstone. When rebuilding, reuse the
        // canonical profile id even if a deleted alias sorts after it.
        if let Some(other) = existing.get(&key) {
            let canonical = format!("conn:{id}:{key}");
            let rank = |r: &Value| (live(r), r["enabled"] == true, r["id"] == canonical);
            if rank(other) > rank(&row) { continue; }
        }
        existing.insert(key, row);
    }
    if enabled.is_none() && !online { return turn_off(tx, existing.into_values(), ts); }
    keys.sort_by_key(|(order, _)| *order);
    let active: Vec<_> = keys.into_iter().map(|(_, key)| key).collect();
    let selected = selected.map(|s| model_key(s, id, default));
    let catalog = ProfileIndex::new(conn);
    let mut seen = HashSet::new();
    for raw in enabled.unwrap_or(&active) {
        let (protocol, model) = model_key(raw, id, default);
        if model.is_empty() || !seen.insert((protocol, model)) { continue; }
        let key = format!("{protocol}:{model}");
        let mut row = existing.remove(&key).unwrap_or(Value::Null);
        let is_selected = selected.map_or(live(&row) && row["selected"] == true, |s| s == (protocol, model));
        let info = catalog.resolve(model, protocol);
        let mut src = json!({
            "schemaVersion":1, "connectionID":id, "catalogKey":key, "endpointID":id,
            "endpointName":conn.str_non_empty(&["display_name"]).unwrap_or(id),
            "baseURL":conn.str_or(&["base_url","endpoint"], ""),
            "endpointEnabled":conn.bool_any(&["enabled"]).unwrap_or(true),
            "endpointOrder":0, "modelEnabled":true, "modelOrder":seen.len()-1,
            "priority":if is_selected {100} else {50}, "capabilities":["chat","retrieval","issue_repair"],
            "wireProtocol":protocol
        });
        let fields = src.as_object_mut().unwrap();
        for (field, value) in [("accountID", account), ("credentialAccount", credential.as_deref())] {
            if let Some(v) = value { fields.insert(field.into(), json!(v)); }
        }
        info.apply(fields);
        if let Value::Object(previous) = source(&row) {
            for (field, value) in previous {
                if !matches!(field.as_str(), "accountID" | "credentialAccount" | "reasoning" | "reasoningSummarySupported") {
                    fields.entry(field).or_insert(value);
                }
            }
        }
        let params = info.parameters(row["parameters_json"].as_str());
        let name = info.entry.str_non_empty(&["display_name"]).unwrap_or(model);
        if row.is_null() {
            let pid = format!("conn:{id}:{key}");
            if occupied.contains(&pid) {
                return Err(StoreError::Conflict("model profile id already in use".into()));
            }
            row = json!({"id":pid,"created_at_ms":ts,"model_name":model,"runtime":"remote",
                "provider":if protocol=="siwc_responses" {"nola-chatgpt"} else {"openai-compatible"}});
        }
        let encoded = src.to_string();
        if live(&row) && row["display_name"] == name && row["enabled"] == true
            && row["selected"] == is_selected && row["parameters_json"] == params && row["source_json"] == encoded
        { continue; }
        row["source_json"] = json!(encoded);
        row["parameters_json"] = json!(params);
        row["display_name"] = json!(name);
        row["selected"] = json!(is_selected);
        row["enabled"] = json!(true);
        row["deleted_at_ms"] = Value::Null;
        if let Some(row) = row.as_object_mut() { row.remove("turned_off"); }
        write_changed(tx, &mut row, ts)?;
    }
    if !online {
        let rows = tx.list_module_records::<Value>("model")?;
        turn_off(tx, rows.into_iter().filter(|row| source(row)["connectionID"] == id), ts)?;
    } else if enabled.is_some() {
        turn_off(tx, existing.into_values(), ts)?;
    }
    Ok(())
}

/// The page with the switches still shows these.
fn turn_off(tx: &StoreTx<'_>, rows: impl Iterator<Item = Value>, ts: i64) -> Result<(), StoreError> {
    disable_profiles(tx, rows.filter(live).map(|mut row| { row["turned_off"] = json!(true); row }), ts).map(drop)
}

pub(crate) fn refresh(store: &Store, conn: &Value, ts: i64) -> Outcome<()> {
    store.with_write_tx(|tx| synchronize(tx, conn, None, None, ts)).storage_err()
}

/// Preserve per-model settings while disabling models. A connection route edit
/// and an explicit selection change must partition the catalog identically.
pub(super) fn partition_route_models(
    route: &mut crate::config::ConnectionConfig,
    previous: Option<&Value>,
    enabled: impl Fn(&str, bool) -> bool,
) -> Outcome<Vec<crate::config::ModelEntry>> {
    let inactive = previous.and_then(|v| v["inactive_models"].as_array()).into_iter().flatten()
        .map(|row| serde_json::from_value(row.clone()).storage_err()).collect::<Outcome<_>>()?;
    Ok(partition_models(&mut route.models, inactive, |m| &m.id, enabled))
}

// Native profile edits move the stored JSON intact, without loading credentials.
fn partition_models<T>(
    active: &mut Vec<T>, previous: Vec<T>, id: impl Fn(&T) -> &str, enabled: impl Fn(&str, bool) -> bool,
) -> Vec<T> {
    let count = active.len();
    let mut inactive = Vec::new();
    let mut seen = HashSet::new();
    for (index, model) in std::mem::take(active).into_iter().chain(previous).enumerate() {
        let name = id(&model);
        if !seen.insert(name.to_owned()) { continue; }
        if enabled(name, index < count) { active.push(model); }
        else { inactive.push(model); }
    }
    inactive
}

pub(super) fn invalidate_web_drafts(tx: &StoreTx<'_>, id: &str) -> Result<(), StoreError> {
    // Invalidate any Web draft opened before this native selection.
    if let Some(Value::Array(mut rows)) = tx.get_kv(WEB_PROFILES)? {
        let mut changed = false;
        for p in rows.iter_mut().filter(|p| p["endpoint"]["id"] == id) {
            p["revision"] = json!(revision(p).saturating_add(1));
            changed = true;
        }
        if changed { tx.set_kv(WEB_PROFILES, &Value::Array(rows))?; }
    }
    Ok(())
}

pub(crate) fn configure(store: &Store, payload: &Value, args: &Value, auto_select: bool) -> Outcome<Value> {
    use crate::config::{KV_APPLIED_CONFIG, load_active_config, open_vault_for_store, prepare_model_edit};
    let input = payload.get("input").unwrap_or(payload);
    let id = pick_str_non_empty(&[input, args], &["connection_id","connectionId"])
        .ok_or_else(|| invalid("missing connection_id"))?;
    let ts = pick_i64(&[input, payload], &["updated_at_ms"]).unwrap_or_else(now_ms);
    let key = format!("model_conn_selections:{id}");
    let version = super::connections::ConnectionVersion::read(store, id, payload, args)?;
    let previous = &version.selection;
    let mut cfg = load_active_config(store);
    let mut conn = version.stored.clone().or_else(|| super::connections::configured_connection_record(store, &cfg, id))
        .ok_or_else(|| ("not_found", format!("model connection '{id}' not found")))?;
    let default = conn["protocols"][0].as_str().unwrap_or("chat_completions");
    let supplied = input.val_any(&["enabled_model_ids","models"]);
    let fallback = previous.as_ref().and_then(|v| v.get("enabled"));
    let enabled: Vec<String> = match supplied.or(fallback) {
        Some(values) => values.as_array().ok_or_else(|| invalid("invalid enabled_model_ids"))?.iter()
            .map(|v| v.as_str().filter(|s| !model_key(s,id,default).1.trim().is_empty())
                .map(str::to_owned).ok_or_else(|| invalid("invalid model key"))).collect::<Outcome<_>>()?,
        None => cfg.llm.connections.iter().find(|c| c.id == id).ok_or_else(|| invalid("missing enabled_model_ids"))?
            .models.iter().map(|m| m.id.clone()).collect(),
    };
    let requested = input.str_non_empty(&["selected_model_id"]);
    let find = |s: &str| enabled.iter().find(|k| model_key(k,id,default) == model_key(s,id,default));
    if requested.is_some_and(|s| find(s).is_none()) { return Err(invalid("selected model is not enabled")); }
    let mut inactive = Vec::new();
    let online = conn["enabled"] != false;
    let configured = if let Some(route) = cfg.llm.connections.iter_mut().find(|c| c.id == id) {
        let names: HashSet<_> = enabled.iter().map(|s| model_key(s, id, default).1).collect();
        inactive = partition_route_models(route, previous.as_ref(), |name, _| names.contains(name))?;
        let mut seen: HashSet<_> = route.models.iter().map(|m| m.id.clone()).collect();
        for raw in &enabled {
            let model = model_key(raw, id, default).1;
            if seen.insert(model.to_owned()) {
                route.models.push(crate::config::ModelEntry { id:model.into(), ..Default::default() });
            }
        }
        let current = &mut cfg.llm.default_model;
        if current.as_ref().is_some_and(|d| d.connection == id && (!online || !names.contains(d.model.as_str()))) {
            *current = None;
        }
        if !online {
            inactive.append(&mut route.models);
        } else if let Some(model) = requested.or_else(|| (auto_select && current.is_none() && enabled.len() == 1)
            .then(|| enabled[0].as_str())) {
            *current = Some(crate::config::DefaultModelSelection {
                connection: id.into(), model: model_key(model, id, default).1.into(),
            });
        }
        true
    } else { false };
    let selected = requested.and_then(find).or_else(|| cfg.llm.default_model.as_ref()
        .filter(|d| d.connection == id).and_then(|d| find(&d.model)))
        .or_else(|| previous.as_ref()?.str_non_empty(&["selected_model_id"]).and_then(find)).cloned();
    let unchanged = previous.as_ref().is_some_and(|v| v["enabled"] == json!(enabled) && v["selected_model_id"] == json!(selected));
    let vault = configured.then(|| open_vault_for_store(store)).transpose().storage_err()?;
    let selection = json!({"connection_id":id,"enabled":enabled,"selected_model_id":selected,"updated_at_ms":ts});
    let committed = store.with_write_tx(|tx| {
        if !version.unchanged(tx, id)? { return Ok(false); }
        synchronize(tx, &conn, Some(&enabled), selected.as_deref(), ts)?;
        if let Some(vault) = vault {
            let saved = prepare_model_edit(&vault, &cfg, version.config.as_ref(), None).map_err(StoreError::Other)?;
            if version.config.as_ref() != Some(&saved) { tx.set_kv(KV_APPLIED_CONFIG, &saved)?; }
        }
        if !unchanged {
            let next = revision(&conn).checked_add(1).ok_or_else(|| StoreError::Other("connection revision exhausted".into()))?;
            if version.stored.is_some() {
                conn["revision"] = json!(next);
                conn["updated_at_ms"] = json!(ts);
                tx.put_module_record("model_connection", id, &conn)?;
            }
            let mut saved = selection.clone();
            saved["revision"] = json!(next);
            if !inactive.is_empty() { saved["inactive_models"] = json!(inactive); }
            tx.set_kv(&key, &saved)?;
            invalidate_web_drafts(tx, id)?;
        }
        Ok(true)
    }).map_err(super::connections::write_error)?;
    if !committed { return Err(("revision_conflict", format!("connection '{id}' changed"))); }
    Ok(json!({"ok":true,"connection_id":id,"enabled_model_ids":enabled,"selected_model_id":selected,"selection":selection}))
}

pub(crate) fn set_connection_capability_override(
    store: &Store,
    payload: &Value,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = payload.get("input").unwrap_or(payload);
    let conn_id = input
        .get("connection_id")
        .or_else(|| input.get("connectionId"))
        .or_else(|| args.get("connection_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'connection_id'".into()))?;
    let model_id = input
        .get("model_id")
        .or_else(|| input.get("modelId"))
        .or_else(|| args.get("model_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'model_id'".into()))?;
    let protocol = normalize_wire_protocol(
        input.str_or(&["protocol"], "chat_completions"),
    );
    let caps = input
        .get("capabilities")
        .or_else(|| input.get("override"))
        .cloned()
        .unwrap_or(Value::Null);
    let ts = input.i64_any(&["updated_at_ms"])
        .unwrap_or_else(now_ms);
    if !caps.is_null() && !caps.is_object() {
        return Err(("invalid_argument", "capabilities must be an object or null".into()));
    }
    let stored = if caps.is_null() { Value::Null } else {
        json!({"connection_id":conn_id, "model_id":model_id, "protocol":protocol,
            "user_override":caps, "updated_at_ms":ts})
    };
    let updated = crate::model_catalog::save_assessment(
        store, conn_id, model_id, &protocol, "user_override", caps, ts,
        args.i64_any(&["__envelope_expected_revision"]).or_else(|| input.i64_any(&["expected_revision"])),
    )?;
    if let Some(conn_rec) = updated.or_else(|| {
        configured_connection_record(store, &crate::config::load_active_config(store), conn_id)
    }) {
        // Re-sync active model profiles for this connection so overrides take effect immediately.
        refresh(store, &conn_rec, ts)?;
        let mut snap = build_connection_snapshot(&conn_rec);
        if let Some(obj) = snap.as_object_mut() {
            obj.insert("connection_id".into(), json!(conn_id));
            obj.insert("model_id".into(), json!(model_id));
            obj.insert("protocol".into(), json!(protocol));
            obj.insert("override".into(), stored);
        }
        return Ok(snap);
    }
    Ok(json!({
        "ok": true,
        "connection_id": conn_id,
        "model_id": model_id,
        "protocol": protocol,
        "override": stored
    }))
}
